use super::*;
use std::cell::RefCell;

const START: GameHour = 1_000_000;

/// A Poland-like theatre: line armies Mitte and Sued in Army Group 1, the armour army Panzer and
/// the wing Nord, the hold group Army Group 2 (WestA, WestB). Orders the step sends change the
/// read-back the way the game's battle-plan read does.
/// An enemy state as hoi4_states lists it: id, victory points, x, z.
type EnemyState = (i64, f64, f64, f64);

struct Game {
    roster: RefCell<Value>,
    enemies: RefCell<Vec<&'static str>>,
    held: RefCell<Vec<i64>>,
    refuse_multi: RefCell<bool>,
    /// every offensive draw refused
    refuse_all: RefCell<bool>,
    /// every division move refused (a row the army panel does not draw)
    refuse_detach: RefCell<bool>,
    /// what hoi4_encirclement_candidates reads
    pockets: RefCell<Value>,
    /// (division id, army, template) as hoi4_supply lists them
    divs: RefCell<Vec<(String, String, String)>>,
    /// division id -> the state it stands in (hoi4_supply state_id)
    div_states: RefCell<HashMap<String, i64>>,
    /// the enemy's states as hoi4_states POL lists them (id, victory points, x, z), when set
    far: RefCell<Option<Vec<EnemyState>>>,
    /// the own front states' centres as hoi4_states GER lists them
    own: RefCell<Vec<(i64, f64, f64)>>,
    /// every delete of one order refused
    refuse_delete: RefCell<bool>,
    /// what hoi4_states POL lists, when set (victory points per state and their controllers)
    pol_rows: RefCell<Option<Value>>,
    /// Poland's land touches ours (hoi4_wars borders list it)
    pol_border: RefCell<bool>,
    /// what hoi4_commanders lists, when set
    commanders: RefCell<Value>,
    /// what hoi4_supply answers, when set (provinces and divisions)
    supply: RefCell<Option<Value>>,
    /// what hoi4_province_graph answers, when set
    graph: RefCell<Option<Value>>,
    calls: RefCell<Vec<(String, Value)>>,
    /// the roster does not show a stop (a read taken before the stop landed)
    stale_stop: RefCell<bool>,
    /// hoi4_supply does not show a detach yet (a read taken before the move landed: the live
    /// in-process division list lagged the verified detach, c9r-l0b F6)
    stale_detach: RefCell<bool>,
    /// every front drawn as a segment (`from_state`) refused
    refuse_segment: RefCell<bool>,
    /// the own states on the Polish border, as hoi4_wars lists them (none when empty)
    own_border: RefCell<Vec<i64>>,
    /// what hoi4_battles answers, when set
    battles: RefCell<Option<Value>>,
    /// what hoi4_template_get answers, when set
    templates: RefCell<Option<Value>>,
    /// every offensive draw read back Diverged: the game drew the arrow to this state instead
    diverge_to: RefCell<Option<i64>>,
    /// what hoi4_war_stats answers, when set
    war_stats: RefCell<Option<Value>>,
}

impl Game {
    fn new() -> Self {
        let army = |name: &str, group: Option<&str>| {
            json!({"army": name, "army_group": group, "commander": "x", "plan": [],
                   "exercising": false, "division_count": 24})
        };
        let mut roster = json!({
            "armies": [army("Mitte", Some("Army Group 1")), army("Sued", Some("Army Group 1")),
                       army("Panzer", Some("Army Group 1")), army("Nord", Some("Army Group 1")),
                       army("WestA", Some("Army Group 2")), army("WestB", Some("Army Group 2")),
                       army("Other", None)],
            "army_groups": [{"army_group": "Army Group 1", "plan": []},
                            {"army_group": "Army Group 2", "plan": []}]});
        // a stray own order on a line army, and an exercising one
        roster["armies"][0]["plan"] =
            json!([{"kind": "front", "executing": false, "offensives": []}]);
        roster["armies"][1]["exercising"] = json!(true);
        roster["armies"][4]["plan"] =
            json!([{"kind": "front", "executing": false, "offensives": []}]);
        Game {
            roster: RefCell::new(roster),
            enemies: RefCell::new(vec![]),
            held: RefCell::new(vec![]),
            refuse_multi: RefCell::new(false),
            refuse_all: RefCell::new(false),
            refuse_detach: RefCell::new(false),
            pockets: RefCell::new(json!({"pockets": []})),
            divs: RefCell::new(vec![]),
            div_states: RefCell::new(HashMap::new()),
            far: RefCell::new(None),
            own: RefCell::new(vec![]),
            refuse_delete: RefCell::new(false),
            pol_rows: RefCell::new(None),
            pol_border: RefCell::new(true),
            commanders: RefCell::new(json!({})),
            supply: RefCell::new(None),
            graph: RefCell::new(None),
            calls: RefCell::new(vec![]),
            stale_stop: RefCell::new(false),
            stale_detach: RefCell::new(false),
            refuse_segment: RefCell::new(false),
            own_border: RefCell::new(vec![]),
            battles: RefCell::new(None),
            templates: RefCell::new(None),
            diverge_to: RefCell::new(None),
            war_stats: RefCell::new(None),
        }
    }
    fn orders(&self) -> Vec<(String, Value)> {
        self.calls
            .borrow()
            .iter()
            .filter(|(_, a)| a.get("request_id").is_some())
            .map(|(n, a)| {
                let mut a = a.clone();
                a.as_object_mut().unwrap().remove("request_id");
                a.as_object_mut().unwrap().remove("lease_token");
                (n.clone(), a)
            })
            .collect()
    }
    fn unit<R>(&self, name: &str, f: impl FnOnce(&mut Value) -> R) -> R {
        let mut roster = self.roster.borrow_mut();
        for (key, field) in [("armies", "army"), ("army_groups", "army_group")] {
            for row in roster[key].as_array_mut().unwrap() {
                if row[field] == json!(name) {
                    return f(row);
                }
            }
        }
        panic!("no unit {name}");
    }
}

impl Tools for Game {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        let army = text(&args["army"]).to_string();
        match name {
            "hoi4_armies" => return Ok(self.roster.borrow().clone()),
            "hoi4_commanders" => return Ok(self.commanders.borrow().clone()),
            "hoi4_wars" => {
                let pol = if *self.pol_border.borrow() {
                    json!([86])
                } else {
                    json!([])
                };
                let mut wars = json!({"wars": {"enemies": *self.enemies.borrow()},
                    "borders": [{"neighbour_tag": "POL", "neighbour_states": pol},
                                {"neighbour_tag": "FRA", "neighbour_states": [28]}]});
                if !self.own_border.borrow().is_empty() {
                    wars["borders"][0]["own_border_states"] = json!(*self.own_border.borrow());
                }
                return Ok(wars);
            }
            "hoi4_overview" => return Ok(json!({"player": "GER"})),
            "hoi4_states" if text(&args["query"]).parse::<i64>().is_ok() => {
                let s: i64 = text(&args["query"]).parse().unwrap();
                let c = if self.held.borrow().contains(&s) {
                    "GER"
                } else {
                    "POL"
                };
                return Ok(json!({"states": [{"state_id": s, "controller": c,
                    "provinces": [{"controller": c}]}]}));
            }
            "hoi4_states" if args["query"] == json!("POL") && self.pol_rows.borrow().is_some() => {
                return Ok(json!({"states": self.pol_rows.borrow().clone().unwrap()}));
            }
            "hoi4_encirclement_candidates" => return Ok(self.pockets.borrow().clone()),
            "hoi4_army_detach" if *self.refuse_detach.borrow() => {
                return Ok(json!({"receipt": {"status": "NotApplied"}}));
            }
            "hoi4_army_offensive" if self.diverge_to.borrow().is_some() => {
                let to = self.diverge_to.borrow().unwrap();
                self.unit(&army, |r| {
                    let plan = r["plan"].as_array_mut().unwrap();
                    let front = plan
                        .iter_mut()
                        .find(|o| o["kind"] == json!("front"))
                        .unwrap();
                    let offs = front["offensives"].as_array_mut().unwrap();
                    let id = 200 + offs.len();
                    offs.push(json!({"id": id, "executing": false, "divisions": 20,
                                     "target": {"states": [to]}}));
                });
                return Ok(json!({"receipt": {"status": "Diverged"}}));
            }
            "hoi4_army_offensive" if *self.refuse_all.borrow() => {
                return Ok(json!({"receipt": {"status": "NotApplied"}}));
            }
            "hoi4_army_offensive" if args["states"].is_array() && *self.refuse_multi.borrow() => {
                return Ok(json!({"receipt": {"status": "NotApplied"}}));
            }
            "hoi4_states" if args["query"] == json!("POL") && self.far.borrow().is_some() => {
                let held = self.held.borrow();
                let rows: Vec<Value> = self
                    .far
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .iter()
                    .map(|(id, vp, x, z)| {
                        let c = if held.contains(id) { "GER" } else { "POL" };
                        json!({"state_id": id, "owner": "POL", "controller": c,
                               "victory_points_total": vp, "x": x, "z": z,
                               "provinces": [{"controller": c}]})
                    })
                    .collect();
                return Ok(json!({"states": rows}));
            }
            "hoi4_states" if args["query"] == json!("GER") => {
                let rows: Vec<Value> = self
                    .own
                    .borrow()
                    .iter()
                    .map(|(id, x, z)| json!({"state_id": id, "controller": "GER", "x": x, "z": z}))
                    .collect();
                return Ok(json!({"states": rows}));
            }
            "hoi4_army_plan" if args["delete_order"].is_i64() && *self.refuse_delete.borrow() => {
                return Ok(json!({"receipt": {"status": "NotApplied"}}));
            }
            "hoi4_army_plan" if args["delete_order"].is_i64() => {
                let id = args["delete_order"].clone();
                self.unit(&army, |r| {
                    for o in r["plan"].as_array_mut().unwrap() {
                        if let Some(offs) = o["offensives"].as_array_mut() {
                            offs.retain(|off| off["id"] != id);
                        }
                    }
                })
            }
            "hoi4_states" => {
                let held = self.held.borrow();
                let rows: Vec<Value> = ints(&args["ids"])
                    .into_iter()
                    .map(|s| {
                        let c = if held.contains(&s) { "GER" } else { "POL" };
                        json!({"state_id": s, "controller": c})
                    })
                    .collect();
                let rows = if args["query"] == json!("POL") {
                    vec![
                        json!({"state_id": 95, "controller": "POL", "victory_points_total": 5}),
                        json!({"state_id": 96, "controller": "POL", "victory_points_total": 1}),
                    ]
                } else {
                    rows
                };
                return Ok(json!({"states": rows}));
            }
            "hoi4_army_front" if args["from_state"].is_i64() && *self.refuse_segment.borrow() => {
                return Ok(json!({"receipt": {"status": "NotApplied"}}));
            }
            "hoi4_army_front" => self.unit(&army, |r| {
                r["plan"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"kind": "front", "executing": false, "offensives": []}))
            }),
            "hoi4_army_offensive" => {
                let states = if args["states"].is_array() {
                    args["states"].clone()
                } else {
                    json!([args["state_id"]])
                };
                self.unit(&army, |r| {
                    let plan = r["plan"].as_array_mut().unwrap();
                    let front = plan
                        .iter_mut()
                        .find(|o| o["kind"] == json!("front"))
                        .unwrap();
                    let offs = front["offensives"].as_array_mut().unwrap();
                    let id = 100 + offs.len();
                    offs.push(json!({"id": id, "executing": false, "target": {"states": states}}));
                })
            }
            "hoi4_army_plan" if args["clear_orders"] == json!(true) => {
                self.unit(&army, |r| r["plan"] = json!([]))
            }
            "hoi4_army_plan" if args["execute"] == json!(false) && *self.stale_stop.borrow() => {}
            "hoi4_army_plan" if args["execute"].is_boolean() => {
                let on = args["execute"].clone();
                self.unit(&army, |r| {
                    for o in r["plan"].as_array_mut().unwrap() {
                        o["executing"] = on.clone();
                        for off in o["offensives"].as_array_mut().unwrap() {
                            off["executing"] = on.clone();
                        }
                    }
                })
            }
            "hoi4_war_stats" if self.war_stats.borrow().is_some() => {
                return Ok(self.war_stats.borrow().clone().unwrap());
            }
            "hoi4_battles" if self.battles.borrow().is_some() => {
                return Ok(self.battles.borrow().clone().unwrap());
            }
            "hoi4_template_get" if self.templates.borrow().is_some() => {
                return Ok(self.templates.borrow().clone().unwrap());
            }
            "hoi4_province_graph" if self.graph.borrow().is_some() => {
                return Ok(self.graph.borrow().clone().unwrap());
            }
            "hoi4_supply" if self.supply.borrow().is_some() => {
                return Ok(self.supply.borrow().clone().unwrap());
            }
            "hoi4_supply" => {
                let rows: Vec<Value> = self
                    .divs
                    .borrow()
                    .iter()
                    .map(|(id, a, t)| {
                        json!({"id": id, "army": a, "template": t,
                               "state_id": self.div_states.borrow().get(id)})
                    })
                    .collect();
                return Ok(json!({"divisions": rows}));
            }
            "hoi4_army_detach" => {
                let into = match args["into"].as_str() {
                    Some(into) => into.to_string(),
                    None => {
                        let mut roster = self.roster.borrow_mut();
                        let rows = roster["armies"].as_array_mut().unwrap();
                        rows.push(
                            json!({"army": "Army 9", "army_group": null, "commander": "x",
                            "plan": [], "exercising": false}),
                        );
                        "Army 9".to_string()
                    }
                };
                let ids = strings(args, "divisions");
                let stale = *self.stale_detach.borrow();
                for d in self.divs.borrow_mut().iter_mut().filter(|_| !stale) {
                    if ids.contains(&d.0) {
                        d.1 = into.clone();
                    }
                }
            }
            "hoi4_army_rename" => {
                let to = text(&args["name"]).to_string();
                self.unit(&army, |r| r["army"] = json!(to.clone()));
                for d in self.divs.borrow_mut().iter_mut() {
                    if d.1 == army {
                        d.1 = to.clone();
                    }
                }
            }
            "hoi4_army_group_create" => {
                let mut roster = self.roster.borrow_mut();
                let n = roster["army_groups"].as_array().unwrap().len() + 1;
                let g = format!("Army Group {n}");
                roster["army_groups"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"army_group": g, "plan": []}));
                let names = strings(args, "armies");
                for row in roster["armies"].as_array_mut().unwrap() {
                    if names.iter().any(|a| row["army"] == json!(a)) {
                        row["army_group"] = json!(g);
                    }
                }
            }
            "hoi4_army_exercise" => {
                for a in strings(args, "armies") {
                    self.unit(&a, |r| r["exercising"] = args["on"].clone());
                }
            }
            _ => {}
        }
        Ok(json!({"receipt": {"status": "Verified"}}))
    }
}

fn plan() -> Value {
    json!({"war": {}, "operations": [
        {"id": "op_pol", "enemies": ["POL"], "prepare_from": "", "execute_on": "at_war_with:POL", "group": "ag",
         "front": {"enemy": "POL", "own_states": [66, 67]},
         "offensive": {"axis": [67, 86, 10], "target_line": [85, 86, 10, 88]},
         "formations": [
            {"army": "Mitte", "role": "line"}, {"army": "Sued", "role": "line"},
            {"army": "Panzer", "role": "mobile", "front": {"enemy": "POL", "own_states": [67]},
             "offensive": {"axis": [67, 10], "target_line": [10]}},
            {"army": "Nord", "role": "wing", "front": {"enemy": "POL", "own_states": [5]},
             "offensive": {"axis": [5, 98], "target_line": [98, 97]}}],
         "holds": [{"id": "west", "facing": ["FRA"],
                    "armies": [{"army": "WestA"}, {"army": "WestB"}], "states": [42]}],
         "phase_lines": [{"id": "pl2", "target_line": [93, 94]}],
         "on_capitulation": {"next": "op_west"}},
        {"id": "op_west", "enemies": ["FRA"], "execute_on": "at_war_with:FRA",
         "formations": [{"army": "Other", "role": "wing"}]}]})
}

/// The step called again and again as the war burst does, until it has nothing to do.
fn burst(state: &mut State, game: &Game, plan: &Value, now: GameHour) -> Vec<String> {
    let mut lines = Vec::new();
    for _ in 0..40 {
        state.pcache = None;
        match step(state, game, plan, "l", now).unwrap() {
            Some(line) => lines.push(line),
            None => break,
        }
    }
    lines
}

fn prepared(state: &mut State, game: &Game, plan: &Value) {
    burst(state, game, plan, START);
    game.calls.borrow_mut().clear();
}

#[test]
fn prepare_reconciles_the_wanted_orders_with_the_read_back() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let sent = game.orders();
    let names: Vec<String> = sent
        .iter()
        .map(|(n, a)| format!("{n} {}", text(&a["army"])))
        .collect();
    assert_eq!(sent[0].0, "hoi4_army_exercise");
    assert_eq!(sent[0].1, json!({"armies": ["Sued"], "on": false}));
    assert_eq!(
        &names[1..],
        [
            "hoi4_army_plan Mitte",
            "hoi4_army_plan WestA",
            "hoi4_army_front Army Group 1",
            "hoi4_army_offensive Army Group 1",
            "hoi4_army_front Army Group 2",
            "hoi4_army_front Panzer",
            "hoi4_army_offensive Panzer",
            "hoi4_army_front Nord",
            "hoi4_army_offensive Nord",
        ]
    );
    assert_eq!(sent[1].1["clear_orders"], json!(true));
    assert_eq!(
        sent[6].1["state_id"],
        json!(86),
        "the front clicks the enemy border state"
    );
    assert_eq!(sent[7].1, json!({"army": "Panzer", "state_id": 10}));
    assert_eq!(
        sent[4].1,
        json!({"army": "Army Group 1", "state_id": 10, "states": [85, 86, 10, 88]})
    );
    // nothing executes in peace, the hold never
    assert!(!sent.iter().any(|(_, a)| a["execute"] == json!(true)));
    // idempotent: the same read-back a day later sends nothing
    game.calls.borrow_mut().clear();
    assert!(burst(&mut state, &game, &plan, START + DAY).is_empty());
    assert!(game.orders().is_empty());
    // a lost order is drawn again (and only that one)
    game.unit("Nord", |r| r["plan"] = json!([]));
    burst(&mut state, &game, &plan, START + 2 * DAY);
    let again: Vec<String> = game
        .orders()
        .iter()
        .map(|(n, a)| format!("{n} {}", text(&a["army"])))
        .collect();
    assert_eq!(again, ["hoi4_army_front Nord", "hoi4_army_offensive Nord"]);
}

#[test]
fn a_missed_target_line_is_drawn_again_twice_then_one_state_at_a_time_twice() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    // the game drew the group's line somewhere else
    game.unit("Army Group 1", |r| {
        r["plan"][0]["offensives"] = json!([{"executing": false, "target": {"states": [90]}}])
    });
    let mut clears = 0;
    let mut drawn = Vec::new();
    for day in 1..10 {
        burst(&mut state, &game, &plan, START + day * DAY);
        clears += game
            .orders()
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["army"] == json!("Army Group 1"))
            .count();
        drawn.extend(
            game.orders()
                .into_iter()
                .filter(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Army Group 1"))
                .map(|(_, a)| a),
        );
        game.calls.borrow_mut().clear();
        game.unit("Army Group 1", |r| {
            r["plan"] = json!([{"kind": "front", "executing": false,
                "offensives": [{"executing": false, "target": {"states": [90]}}]}])
        });
    }
    assert_eq!(clears, 2 * REDRAWS as usize);
    assert_eq!(
        drawn.last(),
        Some(&json!({"army": "Army Group 1", "state_id": 85}))
    );
}

#[test]
fn the_declaration_executes_the_attackers_never_the_hold() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    let executed: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["execute"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert_eq!(executed, ["Panzer", "Nord", "Army Group 1"]);
    assert!(state.done.contains_key("op:op_pol:exec"));
    let roster = game.roster.borrow().clone();
    assert!(executing(&roster, "Army Group 1"));
    assert!(!executing(&roster, "Army Group 2"));
}

#[test]
fn every_attacker_a_wing_too_executes_before_the_declaration_and_the_declaration_waits_for_it() {
    // p101a (28 Nov 2026): the pre-declaration burst executed Army Group 1 and both Panzergruppen;
    // the East Prussian wing (23 divisions, one way in over a large river) held "never alone"
    // for the guard's day-long read and executed at the first war turn, W+3
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.own_border.borrow_mut() = vec![5];
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        {"province": 1, "state_id": 98, "terrain": "urban", "attack_modifier": -0.5,
         "forts_in_history": [],
         "borders": [{"province": 2, "river": "large", "river_share": 1.0,
                      "river_attack_penalty": -0.6}]},
        {"province": 2, "state_id": 5, "terrain": "plains", "attack_modifier": 0.0,
         "borders": []}]}));
    // the declaration is due: the pass runs before the war
    let at = START + DAY;
    state.done.insert("preexec".to_string(), at);
    burst(&mut state, &game, &plan, at);
    let executed: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["execute"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert!(executed.contains(&"Nord".to_string()), "{executed:?}");
    assert!(executed.contains(&"Panzer".to_string()), "{executed:?}");
    assert!(
        executed.contains(&"Army Group 1".to_string()),
        "{executed:?}"
    );
    assert!(
        state.op_notes["op_pol:guard:Nord"].contains("ATTACKS together with"),
        "{:?}",
        state.op_notes.get("op_pol:guard:Nord")
    );
    // every attacker reads executing: nothing holds the declaration
    assert!(pre_pending(&state, at).is_empty());
    // an attacker the roster does not read executing holds it, and is named
    game.unit("Nord", |r| {
        for o in r["plan"].as_array_mut().unwrap() {
            o["executing"] = json!(false);
            for off in o["offensives"].as_array_mut().unwrap() {
                off["executing"] = json!(false);
            }
        }
    });
    // the burst runs again while one is pending and executes it before the declaration
    // (once the step looks again, six hours after a pass with nothing to do)
    game.calls.borrow_mut().clear();
    let lines = burst(&mut state, &game, &plan, at + 7);
    assert!(
        game.orders()
            .iter()
            .any(|(_, a)| a["execute"] == json!(true) && a["army"] == json!("Nord")),
        "{lines:?} {:?}",
        state.op_notes
    );
    assert!(pre_pending(&state, at + 7).is_empty());
    // an execution not read back yet holds the declaration and is named
    state.done.insert(key("op_pol", "prepending"), at + 8);
    state.op_notes.insert(
        "op_pol:prepending".into(),
        "operation op_pol: before the declaration Nord not executing yet".into(),
    );
    let pending = pre_pending(&state, at + 8);
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert!(pending[0].contains("Nord"), "{pending:?}");
    // past the pre-declaration window it holds nothing
    assert!(pre_pending(&state, at + 8 + PRE_EXECUTE + 1).is_empty());
}

#[test]
fn the_pre_declaration_pass_executes_before_any_railway_of_the_prepare() {
    // p101b (28 Nov 2026): the pass's first order was a railway to a starving start province; the
    // mouse wait took the pass's seconds, no attacker executed before the declaration and three
    // executed after it, behind the events it opened
    let starving = |game: &Game| {
        let divisions: Vec<Value> = (0..20)
            .map(|i| json!({"id": format!("a{i}"), "army": "Mitte"}))
            .collect();
        let ids: Vec<Value> = (0..20).map(|i| json!(format!("a{i}"))).collect();
        *game.supply.borrow_mut() = Some(json!({"divisions": divisions, "provinces": [
            {"province_id": 17, "state_id": 86, "divisions": 20, "division_ids": ids,
             "supply": 2.0, "demand": 20.0, "railway_level": 0, "flows": []}]}));
    };
    let plan = plan();
    // in the prepare the starving start province gets its railway
    let game = Game::new();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    starving(&game);
    game.calls.borrow_mut().clear();
    let lines = burst(&mut state, &game, &plan, START + DAY);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("railway toward province 17")),
        "{lines:?}"
    );
    // in the pre-declaration pass the attackers execute and no railway is sent
    let game = Game::new();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    starving(&game);
    game.calls.borrow_mut().clear();
    let at = START + DAY;
    state.done.insert("preexec".to_string(), at);
    state.pcache = None;
    let first = step(&mut state, &game, &plan, "l", at)
        .unwrap()
        .expect("an order");
    assert!(first.contains("execute"), "{first}");
    let lines = burst(&mut state, &game, &plan, at);
    let sent = game.orders();
    assert!(
        !sent.iter().any(|(n, _)| n == "hoi4_railway_build"),
        "{first} {lines:?}"
    );
    let executed: Vec<String> = sent
        .iter()
        .filter(|(_, a)| a["execute"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    for army in ["Panzer", "Nord", "Army Group 1"] {
        assert!(executed.contains(&army.to_string()), "{executed:?}");
    }
}

#[test]
fn a_stalled_line_draws_the_next_phase_line_and_executes_it() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    // the line armies carry the group's executing front (no solo front)
    for a in ["Mitte", "Sued"] {
        game.unit(a, |r| r["plan_executing"] = json!(true));
    }
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    game.calls.borrow_mut().clear();
    // three days on: Poznan taken, the line moved
    *game.held.borrow_mut() = vec![86];
    burst(&mut state, &game, &plan, START + 4 * DAY);
    assert!(game.orders().is_empty(), "a moving line is left alone");
    // nine days without a gain: the phase line
    let lines = burst(&mut state, &game, &plan, START + 13 * DAY);
    assert!(lines[0].contains("line stalled"), "{lines:?}");
    let sent = game.orders();
    assert!(sent.iter().any(|(n, a)| n == "hoi4_army_offensive"
        && *a == json!({"army": "Army Group 1", "state_id": 94, "states": [93, 94]})));
    // the new arrow starts unexecuted on an executing front: stop, then execute
    let group: Vec<&Value> = sent
        .iter()
        .filter(|(n, a)| n == "hoi4_army_plan" && a["army"] == json!("Army Group 1"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(group.len(), 2, "{group:?}");
    assert_eq!(group[0]["execute"], json!(false));
    assert_eq!(group[1]["execute"], json!(true));
    let roster = game.roster.borrow().clone();
    assert_eq!(
        arrow_executing(
            &roster,
            &unit(
                "Army Group 1".into(),
                Role::Group,
                &Value::Null,
                &Value::Null
            ),
            &[93, 94]
        ),
        Some(true)
    );
    assert_eq!(state.done.get("op:op_pol:line"), Some(&1));
    // the mobile army keeps its own line while Warsaw is not held
    assert!(!sent
        .iter()
        .any(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Panzer")));
}

#[test]
fn a_stop_the_roster_does_not_show_yet_is_followed_by_the_execute_not_a_second_stop() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    for a in ["Mitte", "Sued"] {
        game.unit(a, |r| r["plan_executing"] = json!(true));
    }
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    *game.held.borrow_mut() = vec![86];
    burst(&mut state, &game, &plan, START + 4 * DAY);
    game.calls.borrow_mut().clear();
    *game.stale_stop.borrow_mut() = true;
    burst(&mut state, &game, &plan, START + 13 * DAY);
    let group: Vec<Value> = game
        .orders()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_plan" && a["army"] == json!("Army Group 1"))
        .map(|(_, a)| a["execute"].clone())
        .collect();
    assert_eq!(
        group,
        [json!(false), json!(true)],
        "t1939j: execute:false went out twice"
    );
}

#[test]
fn beyond_the_phase_lines_one_enemy_state_by_victory_points() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    game.calls.borrow_mut().clear();
    // the first line and the phase line are held: one state with the most victory points
    *game.held.borrow_mut() = vec![85, 86, 10, 88, 93, 94, 98, 97];
    let lines = burst(&mut state, &game, &plan, START + 4 * DAY);
    assert!(lines.iter().any(|l| l.contains("[95]")), "{lines:?}");
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_offensive"
        && *a == json!({"army": "Army Group 1", "state_id": 95})));
}

#[test]
fn other_steps_cannot_order_an_owned_army() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    refresh(&mut state, &game, &plan, START);
    for owned in [
        "Mitte",
        "Panzer",
        "Nord",
        "WestA",
        "Army Group 1",
        "Army Group 2",
    ] {
        assert!(state.op_owned.contains_key(owned), "{owned}");
    }
    assert!(
        !state.op_owned.contains_key("Other"),
        "op_west has not started"
    );
    game.calls.borrow_mut().clear();
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_move",
            json!({"army": "Mitte", "state_id": 66}),
            "wr",
        )
        .unwrap();
    assert!(!ok && why.starts_with("owned_by_operation"), "{why}");
    let (ok, _) = state
        .act(
            &game,
            "l",
            "hoi4_army_plan",
            json!({"army": "Army Group 1", "execute": true}),
            "wr",
        )
        .unwrap();
    assert!(!ok);
    let (ok, _) = state
        .act(
            &game,
            "l",
            "hoi4_army_group_create",
            json!({"armies": ["Other", "Nord"]}),
            "ag",
        )
        .unwrap();
    assert!(!ok);
    let (ok, _) = state
        .act(
            &game,
            "l",
            "hoi4_army_merge",
            json!({"source": "Nord", "target": "Other"}),
            "cm",
        )
        .unwrap();
    assert!(!ok);
    assert!(
        game.orders().is_empty(),
        "no refused order reached the game"
    );
    // an exercise start keeps only the free armies; new divisions may join a formation
    let (ok, _) = state
        .act(
            &game,
            "l",
            "hoi4_army_exercise",
            json!({"armies": ["Mitte", "Other"], "on": true}),
            "ex",
        )
        .unwrap();
    assert!(ok);
    let (ok, _) = state
        .act(
            &game,
            "l",
            "hoi4_army_merge",
            json!({"source": "Other", "target": "Mitte"}),
            "cm",
        )
        .unwrap();
    assert!(ok);
    let (ok, _) = state
        .act(
            &game,
            "l",
            "hoi4_army_commander",
            json!({"army": "Mitte", "general": "G"}),
            "cg",
        )
        .unwrap();
    assert!(ok, "a general where none leads");
    let sent = game.orders();
    assert_eq!(sent[0].1["armies"], json!(["Other"]));
    // the war step's and the layout's reads leave the owned armies out
    let mut roster = game.roster.borrow().clone();
    hide_owned(&state, &mut roster);
    let left: Vec<&str> = list(&roster, "armies")
        .iter()
        .map(|a| text(&a["army"]))
        .collect();
    assert_eq!(left, ["Other"]);
}

// M3 (live1206b, 1939.10-1940.06: op rows kept their armies while the war went elsewhere; the
// owner asked for an abort that frees them at once): abort runs the finish path mid-war, ends the
// operation without starting its next one and frees its armies
#[test]
fn an_aborted_operation_clears_its_orders_and_frees_its_armies_without_a_next() {
    let game = Game::new();
    let mut plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    game.calls.borrow_mut().clear();
    plan["operations"][0]["abort"] = json!(true);
    let lines = burst(&mut state, &game, &plan, START + 2 * DAY);
    let cleared: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["clear_orders"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert!(!cleared.is_empty(), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("aborted")), "{lines:?}");
    assert!(state.done.contains_key("op:op_pol:end"));
    assert!(!state.done.contains_key("op:op_west:prep"));
    refresh(&mut state, &game, &plan, START + 2 * DAY + 1);
    assert!(
        !state.op_owned.contains_key("Mitte"),
        "the aborted operation's armies are free"
    );
}

#[test]
fn an_operation_aborted_before_it_starts_never_prepares() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["abort"] = json!(true);
    let mut state = State::default();
    refresh(&mut state, &game, &plan, START);
    assert!(state.done.contains_key("op:op_pol:aborted"));
    assert!(!state.done.contains_key("op:op_pol:prep"));
    assert!(!state.op_owned.contains_key("Mitte"));
}

#[test]
fn the_capitulation_clears_the_orders_and_starts_the_next_operation() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    game.calls.borrow_mut().clear();
    *game.enemies.borrow_mut() = vec![];
    let lines = burst(&mut state, &game, &plan, START + 30 * DAY);
    let cleared: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["clear_orders"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert_eq!(cleared, ["Panzer", "Nord", "Army Group 1"]);
    assert!(
        lines.iter().any(|l| l.contains("op_west prepares")),
        "{lines:?}"
    );
    assert!(state.done.contains_key("op:op_pol:end"));
    assert!(state.done.contains_key("op:op_west:prep"));
    refresh(&mut state, &game, &plan, START + 30 * DAY + 1);
    assert!(state.op_owned.contains_key("Other"));
    assert!(
        !state.op_owned.contains_key("Mitte"),
        "Poland's armies are free again"
    );
}

#[test]
fn a_far_line_that_does_not_draw_at_war_is_taken_one_state_at_a_time() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    *game.refuse_multi.borrow_mut() = true;
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 13 * DAY);
    // the refused stroke rests (the step looks again after its quiet six hours)
    burst(&mut state, &game, &plan, START + 13 * DAY + 7);
    let sent = game.orders();
    // never cleared at war
    assert!(
        !sent.iter().any(|(_, a)| a["clear_orders"] == json!(true)),
        "{sent:?}"
    );
    let drawn: Vec<&Value> = sent
        .iter()
        .filter(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Army Group 1"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(drawn.len(), 2, "{drawn:?}");
    assert!(drawn[0]["states"].is_array());
    assert_eq!(*drawn[1], json!({"army": "Army Group 1", "state_id": 93}));
    let roster = game.roster.borrow().clone();
    let group = unit(
        "Army Group 1".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    assert_eq!(arrow_executing(&roster, &group, &[93]), Some(true));
}

#[test]
fn a_mobile_formation_gathers_its_templates_from_the_other_armies_but_not_from_a_wing() {
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![
        d("d1", "Mitte", "Pz"),
        d("d2", "Mitte", "Inf"),
        d("d3", "WestA", "Pz"),
        d("d4", "WestA", "Pz"),
        d("d5", "WestA", "Inf"),
        d("d6", "Nord", "Pz"),
    ];
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Schnell", "role": "mobile",
        "divisions": {"Pz": 4}, "front": {"enemy": "POL", "own_states": [67]},
        "offensive": {"axis": [67, 10], "target_line": [10]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let moves: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_detach" || n == "hoi4_army_rename")
        .collect();
    assert_eq!(
        moves,
        vec![
            (
                "hoi4_army_detach".into(),
                json!({"army": "WestA", "divisions": ["d3", "d4"]})
            ),
            (
                "hoi4_army_detach".into(),
                json!({"army": "Mitte", "divisions": ["d1"], "into": "Army 9"})
            ),
        ]
    );
    // the wing keeps its armour; the formed army gets its own front under the game's name
    assert_eq!(game.divs.borrow()[5].1, "Nord");
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Army 9")));
    // and is not renamed by the prepare (a name is cosmetic; the layout's name step renames it
    // in idle time): the operation keeps ordering it under the game's name
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + DAY / 4 + 1);
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_rename"));
    assert_eq!(resolve(&state, "Schnell"), "Army 9");
}

/// F6 (c9r-l0b, 9 Dec 2026): each of op_poland's three assembly detaches went out twice under
/// consecutive request ids, both Verified: the division list read after the first did not show
/// it yet, and the next step chose the same order again. An order the game took is not sent
/// again unchanged in the same game hour; its effect is read first.
#[test]
fn f6_a_taken_detach_is_not_sent_again_while_the_reads_lag_it() {
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![
        d("d1", "Mitte", "Pz"),
        d("d2", "Mitte", "Inf"),
        d("d3", "WestA", "Pz"),
        d("d4", "WestA", "Pz"),
        d("d5", "WestA", "Inf"),
    ];
    *game.stale_detach.borrow_mut() = true;
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Schnell", "role": "mobile",
        "divisions": {"Pz": 4}, "front": {"enemy": "POL", "own_states": [67]},
        "offensive": {"axis": [67, 10], "target_line": [10]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let detaches: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_detach")
        .map(|(_, a)| a)
        .collect();
    let mut once = detaches.clone();
    once.dedup();
    assert!(!detaches.is_empty());
    assert_eq!(
        detaches, once,
        "the same detach was sent twice: {detaches:?}"
    );
}

#[test]
fn pr193c_armour_trained_after_the_assembly_joins_it_before_the_war() {
    // pr193c (4 Dec 2026): Panzergruppe Ost assembled on 1 April with what stood then; three
    // Panzer divisions of Army 6 were never gathered and fought as another army's echelon
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![
        d("d1", "Mitte", "Pz"),
        d("d2", "Mitte", "Inf"),
        d("d3", "WestA", "Pz"),
        d("d5", "WestA", "Inf"),
    ];
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Schnell", "role": "mobile",
        "divisions": {"Pz": 4}, "front": {"enemy": "POL", "own_states": [67]},
        "offensive": {"axis": [67, 10], "target_line": [10]}});
    let mut state = State::default();
    let mut t = START;
    let asm = |s: &State| {
        s.done
            .contains_key(&key("op_pol", &format!("asm:{}", resolve(s, "Schnell"))))
    };
    while !asm(&state) && t < START + DAY {
        burst(&mut state, &game, &plan, t);
        t += DAY / 4 + 1;
    }
    assert!(asm(&state), "{:?}", state.done);
    let formed = resolve(&state, "Schnell");
    // a Panzer division appears in another army after the assembly
    game.divs.borrow_mut().push(d("d7", "WestA", "Pz"));
    // within the refine interval the assembly stays done
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 2 * DAY);
    assert!(!game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_detach" && a["divisions"] == json!(["d7"])));
    // once the interval has passed (and the operation still prepares) it reads again
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 6 * DAY);
    let sent = game.orders();
    assert!(
        sent.iter().any(|(n, a)| n == "hoi4_army_detach"
            && a["army"] == json!("WestA")
            && a["divisions"] == json!(["d7"])
            && a["into"] == json!(formed)),
        "{sent:?}"
    );
}

#[test]
fn s2aw_a_source_army_not_on_the_map_gives_way_to_the_nearest_free_divisions() {
    // s2aw (5 Dec 2026): op_weser_den's Armee Dänemark was to be assembled `from` 'Armee
    // Garnison Ost', which did not exist in that save line; the assembly read done with nothing
    // moved and the army was 'not on the map' on every [ops] line to the leg's end
    let game = Game::new();
    let d = |id: &str, army: &str| (id.to_string(), army.to_string(), "Inf".to_string());
    *game.divs.borrow_mut() = vec![
        d("d1", "Mitte"),
        d("d2", "Mitte"),
        d("d3", "Mitte"),
        d("d4", "Near"),
        d("d5", "Near"),
        d("d6", "Near"),
        d("d7", "Other"),
        d("d8", "Other"),
    ];
    for (div, st) in [
        ("d1", 90),
        ("d2", 90),
        ("d3", 90),
        ("d4", 66),
        ("d5", 66),
        ("d6", 66),
        ("d7", 67),
        ("d8", 67),
    ] {
        game.div_states.borrow_mut().insert(div.to_string(), st);
    }
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Daenemark", "role": "mobile",
        "from": "Garnison Ost", "divisions": {"Inf": 2},
        "front": {"enemy": "POL", "own_states": [67]},
        "offensive": {"axis": [67, 10], "target_line": [10]}});
    let mut state = State::default();
    for (st, at) in [(67, (0.0, 0.0)), (66, (1.0, 0.0)), (90, (50.0, 0.0))] {
        state.centers.insert(st, at);
    }
    // op_west (owning 'Other', the nearest) has started its own prepare
    state.done.insert(key("op_west", "prep"), START);
    burst(&mut state, &game, &plan, START);
    let moves: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_detach")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        moves.first(),
        Some(&json!({"army": "Near", "divisions": ["d4", "d5"]})),
        "{moves:?}"
    );
    assert!(
        !moves.iter().any(|a| a["army"] == json!("Other")),
        "{moves:?}"
    );
    let note = state.op_notes["op_pol:Daenemark:source"].clone();
    assert!(
        note.contains("its source Garnison Ost is not on the map"),
        "{note}"
    );
}

#[test]
fn s2aw_an_assembly_with_nothing_on_the_map_is_never_read_done() {
    let game = Game::new();
    *game.divs.borrow_mut() = vec![("d1".into(), "Mitte".into(), "Pz".into())];
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Daenemark", "role": "mobile",
        "from": "Garnison Ost", "divisions": {"Inf": 2},
        "front": {"enemy": "POL", "own_states": [67]},
        "offensive": {"axis": [67, 10], "target_line": [10]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(!state.done.contains_key("op:op_pol:asm:Daenemark"));
    let note = state.op_notes["op_pol:Daenemark:assembly"].clone();
    assert!(note.contains("not assembled, not on the map"), "{note}");
    assert!(
        note.contains("its source Garnison Ost is not on the map"),
        "{note}"
    );
    // at the declaration it no longer holds the war, and says why
    mark_due(&mut state, "op_pol", START + 1);
    wake(&mut state);
    burst(&mut state, &game, &plan, START + 2 * DAY);
    assert!(state.done.contains_key("op:op_pol:asm:Daenemark"));
}

#[test]
fn a_declaration_waits_for_an_operation_still_preparing() {
    let plan = json!({"operations": [{"id": "op_poland", "enemies": ["POL"]}]});
    let mut state = State::default();
    assert_eq!(unready(&state, &plan, "POL"), None, "not started");
    state.done.insert(key("op_poland", "prep"), START);
    assert_eq!(unready(&state, &plan, "POL").as_deref(), Some("op_poland"));
    assert_eq!(unready(&state, &plan, "FRA"), None, "another enemy");
    state.done.insert(key("op_poland", "ready"), START);
    assert_eq!(unready(&state, &plan, "POL"), None);
    // an operation executing against another enemy of the war holds no declaration (w47r1)
    let mut low = State::default();
    let plan = json!({"operations": [{"id": "op_low", "enemies": ["HOL", "LUX"]}]});
    low.done.insert(key("op_low", "prep"), START);
    low.done.insert(key("op_low", "exec"), START);
    assert_eq!(unready(&low, &plan, "LUX"), None);
}

#[test]
fn a_failed_assembly_holds_the_war_only_until_its_declaration_is_due() {
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![d("d1", "Mitte", "Pz"), d("d2", "Mitte", "Inf")];
    *game.refuse_detach.borrow_mut() = true;
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Schnell", "role": "mobile",
        "divisions": {"Pz": 1}, "front": {"enemy": "POL", "own_states": [67]},
        "offensive": {"axis": [67, 10], "target_line": [10]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(
        !state.done.contains_key("op:op_pol:ready"),
        "a refused assembly rests and holds the prepare"
    );
    // the declaration is due: the formation that had its try no longer holds the war
    mark_due(&mut state, "op_pol", START + 1);
    // (before the rest of the refused move has run out)
    wake(&mut state);
    burst(&mut state, &game, &plan, START + 2);
    assert!(state.done.contains_key("op:op_pol:ready"));
    assert!(state.done.contains_key("op:op_pol:asm:Schnell"));
    assert!(unready(&state, &plan, "POL").is_none());
    // the line formations' fronts were all drawn (the assembly did not stop the prepare)
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Army Group 2")));
}

#[test]
fn an_operation_already_at_war_prepares_by_the_war_rules_and_executes() {
    // it15 (18 Nov 2026): Italy starts at war with Ethiopia; the prepare cleared every offensive
    // that read back over part of the line until its draws ran out, and nothing executed
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    *game.enemies.borrow_mut() = vec!["POL"];
    for day in 0..6 {
        burst(&mut state, &game, &plan, START + day * DAY);
        game.unit("Army Group 1", |r| {
            if let Some(front) = r["plan"].as_array_mut().and_then(|p| p.first_mut()) {
                for off in front["offensives"].as_array_mut().unwrap() {
                    off["target"]["states"] = json!([85, 90]);
                }
            }
        });
    }
    let sent = game.orders();
    assert!(
        !sent
            .iter()
            .any(|(_, a)| a["army"] == json!("Army Group 1") && a["clear_orders"] == json!(true)),
        "{sent:?}"
    );
    assert!(sent
        .iter()
        .any(|(_, a)| a["army"] == json!("Army Group 1") && a["execute"] == json!(true)));
}

#[test]
fn at_war_an_attacker_whose_offensive_never_draws_executes_its_front() {
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    *game.enemies.borrow_mut() = vec!["POL"];
    *game.refuse_all.borrow_mut() = true;
    for hour in 0..80 {
        burst(&mut state, &game, &plan, START + hour * 7);
    }
    let executed: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["execute"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert!(
        executed.contains(&"Army Group 1".to_string()),
        "{executed:?}"
    );
    assert!(state.done.contains_key("op:op_pol:exec"));
}

#[test]
fn a_stopped_attacker_with_no_arrow_on_its_line_executes_its_front() {
    // it26b (18 Nov 2026): the group was stopped to execute a new arrow that never read back
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key("op:op_pol:exec"));
    *game.refuse_all.borrow_mut() = true;
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([{"kind": "front", "executing": false, "offensives": []}])
    });
    game.calls.borrow_mut().clear();
    for hour in 0..40 {
        burst(&mut state, &game, &plan, START + 2 * DAY + hour * 7);
    }
    assert!(game
        .orders()
        .iter()
        .any(|(_, a)| a["army"] == json!("Army Group 1") && a["execute"] == json!(true)));
    let roster = game.roster.borrow().clone();
    assert!(executing(&roster, "Army Group 1"));
}

#[test]
fn a_hold_army_is_assembled_from_its_own_states_first_never_from_a_lines_own_divisions() {
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![
        d("d1", "Mitte", "Inf"),
        d("d2", "Mitte", "Inf"),
        d("d3", "Mitte", "Inf"),
        d("d5", "Other", "Inf"),
        d("d4", "Other", "Inf"),
    ];
    game.div_states.borrow_mut().insert("d4".into(), 42);
    let mut plan = plan();
    plan["operations"][0]["formations"][0]["divisions"] = json!({"Inf": 2});
    plan["operations"][0]["holds"] = json!([{"id": "guard", "facing": ["FRA"],
        "armies": [{"army": "Guard", "divisions": {"Inf": 2}}], "states": [42]}]);
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let moves: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_detach")
        .collect();
    assert_eq!(
        moves,
        vec![
            (
                "hoi4_army_detach".into(),
                json!({"army": "Other", "divisions": ["d4"]})
            ),
            (
                "hoi4_army_detach".into(),
                json!({"army": "Mitte", "divisions": ["d1"], "into": "Army 9"})
            ),
        ],
        "the division in the hold's state first; Mitte gives only what it does not keep"
    );
    assert_eq!(resolve(&state, "Guard"), "Army 9");
}

#[test]
fn a_player_order_on_an_owned_army_is_refused_outside_the_executor() {
    let mut owned = HashMap::new();
    owned.insert("Mitte".to_string(), "op_pol".to_string());
    owned.insert("__test_publish__".to_string(), "x".to_string());
    publish(&owned);
    let mut args = json!({"army": "Mitte", "state_id": 66});
    let why = guard_outside("hoi4_army_move", &mut args).unwrap_or_default();
    assert!(why.starts_with("owned_by_operation"), "{why}");
    let mut free = json!({"army": "Other", "state_id": 66});
    assert_eq!(guard_outside("hoi4_army_move", &mut free), None);
    let mut read = json!({});
    assert_eq!(guard_outside("hoi4_armies", &mut read), None);
    publish(&HashMap::from([(
        "__test_publish__".to_string(),
        "x".to_string(),
    )]));
}

#[test]
fn the_operations_own_nothing_until_the_army_layout_has_formed() {
    let game = Game::new();
    let mut plan = plan();
    plan["army_layout"] = json!([
        {"name_hint": "Mitte", "state": 64, "role": "strike"},
        {"name_hint": "Later", "state": 64, "role": "guard", "when": "owner:64=GER"}]);
    let mut state = State::default();
    refresh(&mut state, &game, &plan, START);
    assert!(state.op_owned.is_empty());
    assert_eq!(step(&mut state, &game, &plan, "l", START).unwrap(), None);
    assert!(state.op_notes["layout"].contains("Mitte"));
    // the role bound (a dated role is not waited for): the operations own their armies
    state.layout.insert("Mitte".into(), "Mitte".into());
    refresh(&mut state, &game, &plan, START + 1);
    assert!(state.op_owned.contains_key("Mitte"));
    // a layout that never forms holds the operations LAYOUT_WAIT_DAYS at most
    let mut state = State::default();
    refresh(&mut state, &game, &plan, START);
    assert!(state.op_owned.is_empty());
    refresh(&mut state, &game, &plan, START + LAYOUT_WAIT_DAYS * DAY);
    assert!(state.op_owned.contains_key("Mitte"));
}

#[test]
fn an_enemy_in_exile_is_out_of_the_war() {
    // g17j3: Poland in exile stayed in hoi4_wars `enemies`; `wars_won` names it, so the
    // operation against it ends and its armies are free
    let wars = json!({"wars": {"enemies": ["POL", "FRA"], "wars_won": ["POL"]}});
    assert_eq!(war_tags(&wars), vec!["FRA".to_string()]);
    let wars = json!({"wars": {"enemies": ["POL"]}});
    assert_eq!(war_tags(&wars), vec!["POL".to_string()]);
}

#[test]
fn a_line_army_without_an_executing_order_fights_on_its_own_front_after_two_days() {
    let game = Game::new();
    // the old behaviour, kept behind the plan switch (off by default since 19 Nov 2026)
    let mut plan = plan();
    plan["operations"][0]["solo_armies"] = json!(true);
    let plan = plan;
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    // Mitte stands outside the group (no front carries it); Sued executes its own orders
    game.unit("Mitte", |r| {
        r["main_state"] = json!(66);
        r["army_group"] = Value::Null;
    });
    game.unit("Sued", |r| r["plan_executing"] = json!(true));
    *game.enemies.borrow_mut() = vec!["POL"];
    state.war_active = true;
    burst(&mut state, &game, &plan, START + DAY);
    burst(&mut state, &game, &plan, START + DAY + 12);
    assert!(
        !state.done.contains_key("op:op_pol:solo:Mitte"),
        "not before two days"
    );
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 4 * DAY + 1);
    burst(&mut state, &game, &plan, START + 4 * DAY + 8);
    assert!(state.done.contains_key("op:op_pol:solo:Mitte"));
    assert!(
        !state.done.contains_key("op:op_pol:solo:Sued"),
        "an executing army stays"
    );
    let sent: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["army"] == json!("Mitte"))
        .map(|(n, a)| format!("{n} {}", a["execute"]))
        .collect();
    assert_eq!(
        sent,
        [
            "hoi4_army_front null",
            "hoi4_army_offensive null",
            "hoi4_army_plan true"
        ],
        "{:?}",
        game.orders()
    );
    let off = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Mitte"))
        .unwrap()
        .1;
    let line = [85, 86, 10, 88];
    let states = if off["states"].is_array() {
        ints(&off["states"])
    } else {
        vec![off["state_id"].as_i64().unwrap()]
    };
    assert!(states.iter().all(|s| line.contains(s)), "{off}");
    assert!(states.len() <= SOLO_STATES);
}

#[test]
fn an_operation_never_takes_the_armies_of_a_running_one() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"].as_array_mut().unwrap().push(json!(
        {"id": "op_sov", "enemies": ["SOV"], "execute_on": "at_war_with:SOV",
         "formations": [{"army": "Mitte", "role": "line"}, {"army": "Other", "role": "wing"}]}));
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    // the Soviet Union declares in the middle of the Polish war
    *game.enemies.borrow_mut() = vec!["POL", "SOV"];
    burst(&mut state, &game, &plan, START + 2 * DAY);
    assert!(!state.done.contains_key("op:op_sov:prep"));
    assert!(state.op_notes["op_sov"].contains("waits for operation op_pol"));
    assert_eq!(
        state.op_owned.get("Mitte").map(String::as_str),
        Some("op_pol")
    );
}

#[test]
fn an_operation_whose_trigger_held_prepares_with_its_free_formations_only() {
    // w150a (29 Nov 2026): op_france named Panzergruppe Nord (op_lowlands') as its second wave
    // and waited for op_lowlands to finish: no prepare before the declaration hour
    let game = Game::new();
    let mut plan = plan();
    plan["operations"].as_array_mut().unwrap().push(json!(
        {"id": "op_fra", "enemies": ["FRA"], "prepare_from": "", "execute_on": "at_war_with:HOL",
         "formations": [{"army": "Other", "role": "line"}, {"army": "Panzer", "role": "mobile"}]}));
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    assert!(
        state.done.contains_key("op:op_fra:prep"),
        "{:?}",
        state.op_notes.get("op_fra")
    );
    // its own prepare runs (its status note replaces the start note)
    assert!(
        !state.op_notes["op_fra"].contains("waits for operation"),
        "{}",
        state.op_notes["op_fra"]
    );
    // the shared formation stays with the operation that started first
    assert_eq!(
        state.op_owned.get("Panzer").map(String::as_str),
        Some("op_pol")
    );
    assert_eq!(
        state.op_owned.get("Other").map(String::as_str),
        Some("op_fra")
    );
}

#[test]
fn the_prepare_names_supply_work_the_game_did_not_queue_and_does_not_ask_again() {
    // p141b (29 Nov 2026): railway toward 9470/3283 refused railway_not_queued 5 times
    let mut state = State {
        last_ok: Some(false),
        ..Default::default()
    };
    supply_work_queued(
        &mut state,
        "op",
        9470,
        66,
        15,
        0.55,
        "operation op: supply before the attack: railway toward province 9470: false railway_not_queued: Shift+Click queued no railway within 5 s",
        START,
    );
    assert!(state.done.contains_key("op:op:prailno:9470"));
    state.last_ok = Some(true);
    supply_work_queued(
        &mut state,
        "op",
        3283,
        63,
        5,
        0.45,
        "ok: true Verified",
        START + 1,
    );
    let note = &state.op_notes["op:supply_work"];
    assert!(
        note.contains("province 9470 (state 66) NOT QUEUED: 15 divisions stay at 55%"),
        "{note}"
    );
    assert!(note.contains("railway_not_queued"), "{note}");
    assert!(note.contains("province 3283 (state 63) queued"), "{note}");
    assert!(
        note.starts_with("operation op: supply work: railway"),
        "{note}"
    );
    // the declaration's hold names it
    assert!(short_notes(&state, "op")
        .iter()
        .any(|n| n.contains("NOT QUEUED")));
    // a deferred order is not an answer: asked again
    state.last_ok = None;
    state.done.insert("op:op:prail:777".into(), START);
    supply_work_queued(
        &mut state,
        "op",
        777,
        1,
        2,
        0.1,
        "x: false deferred: the lanes",
        START + 2,
    );
    assert!(!state.done.contains_key("op:op:prail:777"));
    assert!(!state.done.contains_key("op:op:prailno:777"));
}

#[test]
fn a_front_with_divisions_that_does_not_execute_beside_an_executing_one_is_idle() {
    // p141b (29 Nov 2026): Panzergruppe Nord's second front (3 divisions) unexecuted W+1.4-W+8.5
    let roster = |second: Value| {
        json!({"armies": [{"army": "Pz", "plan": [
            {"kind": "front", "executing": true, "divisions": 8,
             "offensives": [{"id": 27, "executing": true, "divisions": 8}]},
            second]}]})
    };
    let r = roster(json!({"kind": "front", "executing": false, "divisions": 3, "offensives": []}));
    assert!(idle_arrows(&r, "Pz"));
    // an empty front, or one that executes, holds nobody still
    let r = roster(json!({"kind": "front", "executing": false, "divisions": 0, "offensives": []}));
    assert!(!idle_arrows(&r, "Pz"));
    let r = roster(json!({"kind": "front", "executing": true, "divisions": 3, "offensives": []}));
    assert!(!idle_arrows(&r, "Pz"));
    // nothing executes at all (before the war's execute): not this check's
    let r = json!({"armies": [{"army": "Pz", "plan": [
        {"kind": "front", "executing": false, "divisions": 3, "offensives": []}]}]});
    assert!(!idle_arrows(&r, "Pz"));
}

#[test]
fn a_lone_line_army_in_no_group_carries_the_operations_front() {
    // w150a (29 Nov 2026): op_france's only line army on the map stood in no group, so no unit
    // faced Luxembourg (the opening read "0 divisions facing it ... ()")
    let op = json!({"id": "op_fra", "enemies": ["FRA", "LUX"],
        "front": {"enemy": "LUX", "enemies": ["BEL"], "own_states": [42], "click_state": 8},
        "offensive": {"axis": [42, 8, 18], "target_line": [8, 18]},
        "formations": [{"army": "Other", "role": "line"}, {"army": "Rhein", "role": "line"}]});
    let roster = Game::new().roster.borrow().clone();
    let state = State::default();
    let (got, group) = units(&state, "op_fra", &op, &roster);
    assert!(group.is_none());
    let other = got.iter().find(|u| u.name == "Other").unwrap();
    assert_eq!(other.role, Role::Wing);
    assert_eq!(other.enemy, "LUX");
    assert!(other.enemies.iter().any(|e| e == "BEL"), "{other:?}");
    // two line armies on the map: the group is formed in the prepare, nobody fronts alone
    let mut roster2 = roster.clone();
    roster2["armies"].as_array_mut().unwrap().push(
        json!({"army": "Rhein", "army_group": null, "commander": "x", "plan": [],
                     "exercising": false, "division_count": 9}),
    );
    let (got, _) = units(&state, "op_fra", &op, &roster2);
    assert!(got.iter().all(|u| u.role != Role::Wing), "{got:?}");
}

#[test]
fn a_cut_army_name_is_found_on_the_map() {
    let roster = json!({"armies": [{"army": "Grenzschutz Ostpreus"}, {"army": "Nord"}]});
    assert_eq!(
        on_map(&roster, "Grenzschutz Ostpreussen"),
        "Grenzschutz Ostpreus"
    );
    let roster = json!({"armies": [{"army": "Panzergrup"}, {"army": "Army 1"}]});
    assert_eq!(
        on_map(&roster, "Panzergruppe Nord"),
        "Panzergrup",
        "cut at ten (qc4)"
    );
    assert_eq!(
        on_map(&roster, "Army 12"),
        "Army 12",
        "a short name is never a cut one"
    );
    assert_eq!(on_map(&roster, "Nord"), "Nord");
    assert_eq!(
        on_map(&roster, "Nordwest"),
        "Nordwest",
        "short names are never cut"
    );
}

#[test]
fn a_strike_formation_fights_as_one_stack_and_waits_for_supply_and_organisation() {
    let mut k = json!({"stack": 3, "widen": true, "rest": 0.35, "rest_days": 10, "max_days": 12});
    concentrate(&mut k);
    assert_eq!(k["stack"], json!(0));
    assert_eq!(k["widen"], json!(false));
    assert_eq!(k["feed"], json!(false));
    assert_eq!(k["garrison"], json!(false));
    assert_eq!(k["rest_days"], json!(STRIKE_REST_DAYS));
    assert_eq!(k["worn_gate"], json!(STRIKE_WORN));
    assert_eq!(k["supply_gate"], json!(STRIKE_SUPPLY));
    assert_eq!(k["max_days"], json!(STRIKE_MAX_DAYS));
    assert!(k["rest"].as_f64().unwrap() <= 0.25);
}

struct Contact;
impl Tools for Contact {
    fn call(&self, name: &str, _args: &Value) -> Result<Value> {
        Ok(match name {
            "hoi4_states" => json!({"states": [
                {"state_id": 86, "controller": "POL", "victory_points_total": 10},
                {"state_id": 87, "controller": "POL", "victory_points_total": 12},
                {"state_id": 762, "controller": "POL", "victory_points_total": 5},
                {"state_id": 98, "controller": "GER", "victory_points_total": 5},
                {"state_id": 88, "controller": "POL", "victory_points_total": 24},
                {"state_id": 10, "controller": "POL", "victory_points_total": 26}]}),
            _ => json!({}),
        })
    }
}

#[test]
fn a_stalled_line_rolls_on_to_the_enemy_states_the_front_touches() {
    let wars = json!({"borders": [{"neighbour_tag": "POL", "neighbour_states": [86, 87, 762, 98, 88]},
                                  {"neighbour_tag": "FRA", "neighbour_states": [28]}]});
    // touching and not held, the most victory points first; Warsaw (not touching) is not in it
    assert_eq!(
        contact_line(&Contact, &wars, &["POL".to_string()], "GER"),
        vec![88, 87, 86]
    );
}

#[test]
fn a_strike_formation_marches_to_its_start_state_before_the_war() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["formations"][2]["drive"] = json!("strike");
    let mut state = State::default();
    game.unit("Panzer", |r| r["states"] = json!({"71": 24}));
    burst(&mut state, &game, &plan, START);
    let marches: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, a)| n == "hoi4_army_move" && a["army"] == json!("Panzer"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(marches, [json!({"army": "Panzer", "state_id": 67})]);
    assert!(
        !state.done.contains_key("op:op_pol:ready"),
        "not ready on the march"
    );
    // arrived: ready
    game.unit("Panzer", |r| r["states"] = json!({"67": 20, "71": 4}));
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key("op:op_pol:ready"));
}

#[test]
fn a_line_army_standing_a_week_on_the_groups_front_is_driven_one_at_a_time() {
    let game = Game::new();
    // the old behaviour, kept behind the plan switch (off by default since 19 Nov 2026)
    let mut plan = plan();
    plan["operations"][0]["solo_armies"] = json!(true);
    let plan = plan;
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    // both line armies stand still on the group's executing front
    for n in ["Mitte", "Sued"] {
        game.unit(n, |r| {
            r["main_state"] = json!(66);
            r["army_group"] = json!("Army Group 1");
        });
    }
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    burst(&mut state, &game, &plan, START + 4 * DAY);
    let driven = |s: &State| {
        ["Mitte", "Sued"]
            .iter()
            .filter(|n| s.done.contains_key(&format!("op:op_pol:drive:{n}")))
            .count()
    };
    assert_eq!(driven(&state), 0, "not before a week");
    burst(&mut state, &game, &plan, START + (STUCK_DAYS + 5) * DAY);
    burst(&mut state, &game, &plan, START + (STUCK_DAYS + 6) * DAY);
    assert_eq!(
        driven(&state),
        1,
        "one army of the group leaves its front: {:?}",
        state
            .done
            .iter()
            .filter(|(k, _)| k.contains(":at"))
            .map(|(k, v)| format!("{k}={}", v - START))
            .collect::<Vec<_>>()
    );
}

#[test]
fn an_operation_is_preparing_from_its_start_until_it_reads_back_ready() {
    let mut state = State::default();
    assert!(!preparing(&state));
    state.done.insert(key("op_x", "prep"), 0);
    assert!(preparing(&state), "started, nothing read back yet");
    state.done.insert(key("op_x", "ready"), 10);
    assert!(!preparing(&state), "ready: the lanes alternate again");
    state.done.remove(&key("op_x", "ready"));
    state.done.insert(key("op_x", "end"), 20);
    assert!(!preparing(&state), "an ended operation prepares nothing");
}

#[test]
fn by_default_an_idle_line_army_gets_no_front_of_its_own_and_is_not_driven() {
    let mut state = State::default();
    let plan = plan();
    let op = &plan["operations"][0];
    let roster = json!({"armies": [{"army": "Mitte", "army_group": "ag", "main_state": 66,
        "plan": [], "plan_executing": false}], "army_groups": []});
    let wars = vec!["POL".to_string()];
    for day in 0..20 {
        solo_watch(&mut state, "op_pol", op, &roster, &wars, START + day * DAY);
    }
    assert!(!state
        .done
        .keys()
        .any(|k| k.contains("solo:") || k.contains("drive:")));
}

#[test]
fn the_groups_front_and_offensive_are_drawn_before_any_assembly_or_march() {
    // the planning bonus grows only while the line stands: the group's line first (rs5/rs6,
    // 19 Nov 2026: drawn after the assembly and the marches, six game days later)
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![d("d1", "Mitte", "Pz"), d("d2", "Mitte", "Inf")];
    let mut plan = plan();
    plan["operations"][0]["armour"] = json!("strike");
    plan["operations"][0]["formations"][2] = json!({"army": "Schnell", "role": "mobile",
        "drive": "strike", "divisions": {"Pz": 1}, "front": {"enemy": "POL", "own_states": [67]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let names: Vec<String> = game
        .orders()
        .iter()
        .map(|(n, a)| format!("{n} {}", text(&a["army"])))
        .collect();
    let at = |what: &str| names.iter().position(|n| n == what).unwrap();
    assert!(at("hoi4_army_offensive Army Group 1") < at("hoi4_army_detach Mitte"));
    assert!(at("hoi4_army_front Army Group 1") < at("hoi4_army_front Army Group 2"));
}

#[test]
fn a_ready_operation_awaits_its_war_until_it_executes() {
    let plan = json!({"operations": [{"id": "op_x", "enemies": ["POL", "LIT"]}]});
    let mut state = State::default();
    state.done.insert(key("op_x", "prep"), 0);
    assert!(!awaiting_war(&state), "still preparing");
    state.done.insert(key("op_x", "ready"), 10);
    assert!(awaiting_war(&state));
    assert!(awaiting_war_on(&state, &plan, "POL"));
    assert!(!awaiting_war_on(&state, &plan, "FRA"));
    state.done.insert(key("op_x", "exec"), 20);
    state.done.insert(key("op_x", "fought:POL"), 20);
    assert!(!awaiting_war(&state), "executing");
    assert!(!awaiting_war_on(&state, &plan, "POL"));
    // the operation's later enemy, not fought yet, still waits for its declaration
    assert!(awaiting_war_on(&state, &plan, "LIT"));
    state.done.insert(key("op_x", "end"), 30);
    assert!(!awaiting_war_on(&state, &plan, "LIT"));
}

#[test]
fn an_armour_formation_on_the_spearhead_switch_fights_on_its_own_spearhead() {
    // the owner's war model (19 Nov 2026): with `armour: "spearhead"` the armour advances on the
    // game's spearhead order painted to its axis's deepest state; the direct moves are the default
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["armour"] = json!("spearhead");
    plan["operations"][0]["formations"][2] = json!({"army": "Panzer", "role": "mobile",
        "drive": "strike", "front": {"enemy": "POL", "own_states": [67], "click_state": 87},
        "offensive": {"axis": [67, 87, 10], "target_line": [87, 10, 92]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let panzer: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(n, a)| a["army"] == json!("Panzer") && n != "hoi4_army_move")
        .collect();
    assert_eq!(panzer[0].0, "hoi4_army_front");
    assert_eq!(
        panzer[0].1["from_state"],
        json!(67),
        "a narrow front in peace"
    );
    assert_eq!(panzer[1].0, "hoi4_army_offensive");
    assert_eq!(panzer[1].1["spearhead"], json!(true));
    // one stroke from the front to the thrust's deepest state (its axis: 87, then 10)
    assert_eq!(panzer[1].1["state_id"], json!(10));
    assert!(panzer[1].1.get("states").is_none());
    // the direct-move engine (`armour: "strike"`): no front of its own; without the key the
    // spearhead is the default (s7n, 24 Nov 2026)
    let game = Game::new();
    plan["operations"][0]["armour"] = json!("strike");
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(!game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Panzer")));
}

#[test]
fn a_spearhead_covers_its_line_by_the_path_it_was_painted_through() {
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "POL"}),
        &Value::Null,
    );
    u.spear = true;
    let roster = json!({"armies": [{"army": "Panzer", "plan": [{"kind": "front", "offensives": [
        {"executing": true, "path_states": [67, 87, 10, 92], "target": {"states": [92]}}]}]}]});
    assert_eq!(arrow_executing(&roster, &u, &[10, 92]), Some(true));
    assert_eq!(arrow_executing(&roster, &u, &[90]), None);
}

#[test]
fn a_spearhead_that_misses_gives_way_to_the_armours_offensive_line() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Panzer", "role": "mobile",
        "drive": "strike", "front": {"enemy": "POL", "own_states": [67], "click_state": 87},
        "offensive": {"axis": [67, 87, 10], "target_line": [87, 10, 92]}});
    plan["operations"][0]["armour"] = json!("spearhead");
    let mut state = State::default();
    game.unit("Panzer", |r| r["states"] = json!({"67": 24}));
    // the spear reads back elsewhere: one redraw, then the offensive line
    game.unit("Panzer", |r| {
        r["plan"] = json!([{"kind": "front", "offensives": [
            {"executing": false, "path_states": [67, 88], "target": {"states": [88]}}]}])
    });
    state.done.insert(key("op_pol", "redraw:Panzer:87-10"), 1);
    burst(&mut state, &game, &plan, START);
    assert!(state.done.contains_key(&key("op_pol", "nospear:Panzer")));
    let (units, _) = units(
        &state,
        "op_pol",
        &plan["operations"][0],
        &game.roster.borrow(),
    );
    assert!(!units.iter().any(|u| u.spear));
}

#[test]
fn a_spearhead_stuck_on_a_state_leaves_it_to_the_infantry_and_goes_on() {
    // qt1 (19 Nov 2026): Panzergruppe Ost stood 35 days in Lodz on its Warsaw spearhead
    let game = Game::new();
    *game.held.borrow_mut() = vec![87];
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "POL"}),
        &Value::Null,
    );
    u.spear = true;
    u.line = vec![87, 10];
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    let op_line = [10, 90, 92];
    let first = spear_line(&mut state, "op", &roster, &u, "GER", &game, &op_line, START);
    assert_eq!(first, vec![10], "Lodz taken: Warsaw next");
    let later = spear_line(
        &mut state,
        "op",
        &roster,
        &u,
        "GER",
        &game,
        &op_line,
        START + 5 * DAY,
    );
    assert_eq!(later, vec![10], "kept while it may still fall");
    let stuck = spear_line(
        &mut state,
        "op",
        &roster,
        &u,
        "GER",
        &game,
        &op_line,
        START + 11 * DAY,
    );
    assert_ne!(stuck, vec![10], "given up after STRIKE_MAX_DAYS");
    assert_eq!(stuck.len(), 1);
    assert!(state.done.contains_key(&key("op", "spearskip:Panzer:10")));
}

#[test]
fn a_wing_standing_before_its_first_state_attacks_the_next_one() {
    let game = Game::new();
    game.unit("Nord", |r| r["states"] = json!({"5": 17}));
    // East Prussia is own land
    game.held.borrow_mut().push(5);
    let u = unit(
        "Nord".into(),
        Role::Wing,
        &json!({"enemy": "POL", "own_states": [5]}),
        &json!({"axis": [5, 807], "target_line": [807, 98, 97]}),
    );
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let mut wanted = vec![807, 98, 97];
    let r = wing_stall(
        &mut state,
        &game,
        "op",
        &u,
        "GER",
        &roster,
        &mut wanted,
        "l",
        START,
    )
    .unwrap();
    assert!(r.is_none());
    let mut wanted = vec![807, 98, 97];
    let r = wing_stall(
        &mut state,
        &game,
        "op",
        &u,
        "GER",
        &roster,
        &mut wanted,
        "l",
        START + 4 * DAY,
    )
    .unwrap();
    assert!(r.is_none(), "not yet {WING_STALL_DAYS} days");
    let mut wanted = vec![807, 98, 97];
    let r = wing_stall(
        &mut state,
        &game,
        "op",
        &u,
        "GER",
        &roster,
        &mut wanted,
        "l",
        START + WING_STALL_DAYS * DAY,
    )
    .unwrap();
    assert!(r.is_some());
    assert_eq!(wanted, vec![98, 97]);
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_plan"
        && a["army"] == json!("Nord")
        && a["clear_orders"] == json!(true)));
    // later calls want the next line at once, and divisions across the border keep it
    game.unit("Nord", |r| r["states"] = json!({"5": 10, "98": 7}));
    let roster = game.roster.borrow().clone();
    let mut wanted = vec![807, 98, 97];
    let r = wing_stall(
        &mut state,
        &game,
        "op",
        &u,
        "GER",
        &roster,
        &mut wanted,
        "l",
        START + 20 * DAY,
    )
    .unwrap();
    assert!(r.is_none());
    assert_eq!(wanted, vec![98, 97]);
}

#[test]
fn two_armour_formations_meet_in_a_pockets_neck_hold_the_ring_and_go_on() {
    let game = Game::new();
    for (name, main) in [("Panzer", 67), ("Sued", 66), ("Mitte", 63)] {
        game.unit(name, |r| r["main_state"] = json!(main));
    }
    *game.pockets.borrow_mut() = json!({"pockets": [
        {"already_cut_off": false, "pincer_ready": true, "capital_inside": false,
         "neck_states": [{"state_id": 87}, {"state_id": 88}], "pocket_states": [{"state_id": 90}]},
        {"already_cut_off": false, "pincer_ready": true, "capital_inside": false,
         "neck_states": [{"state_id": 87}], "pocket_states": [{"state_id": 86}]}]});
    let mut state = State::default();
    for (s, p) in [
        (87, (10.0, 0.0)),
        (67, (12.0, 0.0)),
        (66, (9.0, 0.0)),
        (63, (40.0, 0.0)),
    ] {
        state.centers.insert(s, p);
    }
    let strikers: Vec<String> = ["Panzer", "Sued", "Mitte"].map(String::from).to_vec();
    let fighting: HashSet<String> = ["POL".to_string()].into_iter().collect();
    let best: HashMap<i64, (i64, f64)> = [(87, (584, 10.0)), (86, (6, 10.0))].into_iter().collect();
    let roster = game.roster.borrow().clone();
    let step = |state: &mut State, now| {
        pocket_step(
            state, &game, &roster, &strikers, &fighting, &best, "GER", now,
        )
        .unwrap()
    };
    // the one-neck pocket (the two-neck one is passed over); the two nearest formations
    let pk = step(&mut state, START).expect("a pocket");
    assert_eq!(pk.province, 584);
    assert!(!pk.closed);
    assert_eq!(pk.arms, vec!["Sued".to_string(), "Panzer".to_string()]);
    // the neck taken: the ring is closed and counted, the arms hold
    game.held.borrow_mut().push(87);
    let pk = step(&mut state, START + DAY).expect("held");
    assert!(pk.closed);
    assert_eq!(state.done.get("op:pockets_closed"), Some(&1));
    // the pocket's states taken: the armour goes on
    game.held.borrow_mut().push(86);
    assert!(step(&mut state, START + 2 * DAY).is_none());
    assert!(!state.done.contains_key("pocket:neck"));
}

#[test]
fn a_pockets_neck_not_taken_in_time_is_given_up_and_not_tried_again_soon() {
    let game = Game::new();
    for (name, main) in [("Panzer", 67), ("Sued", 66)] {
        game.unit(name, |r| r["main_state"] = json!(main));
    }
    *game.pockets.borrow_mut() = json!({"pockets": [
        {"already_cut_off": false, "pincer_ready": true, "capital_inside": false,
         "neck_states": [{"state_id": 87}], "pocket_states": [{"state_id": 86}]}]});
    let mut state = State::default();
    for (s, p) in [(87, (10.0, 0.0)), (67, (12.0, 0.0)), (66, (9.0, 0.0))] {
        state.centers.insert(s, p);
    }
    let strikers: Vec<String> = ["Panzer", "Sued"].map(String::from).to_vec();
    let fighting: HashSet<String> = ["POL".to_string()].into_iter().collect();
    let best: HashMap<i64, (i64, f64)> = [(87, (584, 10.0))].into_iter().collect();
    let roster = game.roster.borrow().clone();
    let step = |state: &mut State, now| {
        pocket_step(
            state, &game, &roster, &strikers, &fighting, &best, "GER", now,
        )
        .unwrap()
    };
    assert!(step(&mut state, START).is_some());
    assert!(step(&mut state, START + POCKET_CLOSE_DAYS * DAY).is_none());
    assert!(step(&mut state, START + (POCKET_CLOSE_DAYS + 3) * DAY).is_none());
    assert_eq!(state.done.get("op:pockets_closed"), None);
}

#[test]
fn a_mobile_formation_sends_its_other_templates_to_the_line_most_short_of_its_divisions() {
    // g17k, g17m: Panzergruppe Ost was the game's start army with 17 infantry divisions; the
    // armour column marched to its narrow front with them
    let game = Game::new();
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![
        d("p1", "Panzer", "Pz"),
        d("i1", "Panzer", "Inf"),
        d("i2", "Panzer", "Inf"),
        d("m1", "Mitte", "Inf"),
        d("m2", "Mitte", "Inf"),
        d("s1", "Sued", "Inf"),
        d("p2", "Other", "Pz"),
        d("p3", "Other", "Pz"),
    ];
    let mut plan = plan();
    plan["operations"][0]["formations"][0]["divisions"] = json!({"Inf": 2});
    plan["operations"][0]["formations"][1]["divisions"] = json!({"Inf": 4});
    plan["operations"][0]["formations"][2]["divisions"] = json!({"Pz": 2});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let moves: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_detach")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        moves.first(),
        Some(&json!({"army": "Panzer", "divisions": ["i1", "i2"], "into": "Sued"})),
        "the infantry leaves first, to Sued (1 of 4) rather than Mitte (2 of 2): {moves:?}"
    );
    assert!(
        moves
            .iter()
            .any(|m| m == &json!({"army": "Other", "divisions": ["p2"], "into": "Panzer"})),
        "then the armour is gathered in: {moves:?}"
    );
}

#[test]
fn a_line_army_outside_the_group_before_the_war_forms_the_group_again_with_it() {
    // g17m: the group was formed in 1936 of the two line armies that existed; Armee Süd formed
    // later and stood outside it on the war day with no front and no planning bonus
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!(null));
    let plan = plan();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let groups: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_group_create")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        groups.first(),
        Some(&json!({"armies": ["Mitte", "Sued"]})),
        "{groups:?}"
    );
    // at war, once the operation executes, it is never regrouped
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!(null));
    let mut state = State {
        war_active: true,
        ..State::default()
    };
    state.done.insert(key("op_pol", "exec"), START);
    burst(&mut state, &game, &plan, START);
    assert!(game
        .orders()
        .iter()
        .all(|(n, _)| n != "hoi4_army_group_create"));
}

#[test]
fn p10a_a_line_army_formed_after_the_group_joins_it_at_war_before_the_operation_executes() {
    // p10a (5 Dec 2026): op_france formed Army Group 1 on 1939.09.27 of the two armies present;
    // Armee Weißrussland (09.28) and Armee Rhein (09.29) formed later, Germany stayed at war
    // with France and Britain, and both stood outside the group to the end (10.24)
    let mut plan = plan();
    plan["operations"][1]["execute_on"] = json!("at_war_with:SOV");
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!(null));
    *game.enemies.borrow_mut() = vec!["ENG"];
    let mut state = State {
        war_active: true,
        ..State::default()
    };
    burst(&mut state, &game, &plan, START);
    assert_eq!(
        group_creates(&game).first(),
        Some(&json!({"armies": ["Mitte", "Sued"]})),
        "{:?}",
        game.orders()
    );
}

#[test]
fn a_plan_group_army_this_operation_holds_with_never_joins_its_group() {
    // bed c41d: the plan's group listed the five armies of a later operation; the pre-war regroup
    // took the Westwall hold's army into the Polish group and the hold front kept no division
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!(null));
    game.unit("WestA", |r| r["army_group"] = json!(null));
    game.unit("Nord", |r| r["army_group"] = json!(null));
    let mut plan = plan();
    plan["army_group"] =
        json!([{"id": "ag", "armies": ["Mitte", "Sued", "Nord", "WestA", "WestB"]}]);
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let groups: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_group_create")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        groups.first(),
        Some(&json!({"armies": ["Mitte", "Sued"]})),
        "{groups:?}"
    );
}

#[test]
fn a_hold_whose_second_army_was_never_formed_fronts_with_the_army_it_has() {
    // g17m: Armee West Süd never existed; the hold waited for a group of two and the West
    // stood without a front
    let game = Game::new();
    game.roster.borrow_mut()["armies"]
        .as_array_mut()
        .unwrap()
        .retain(|a| a["army"] != json!("WestB"));
    game.unit("WestA", |r| r["army_group"] = json!(null));
    let plan = plan();
    let state = State::default();
    let roster = game.roster.borrow().clone();
    let (units, _) = units(&state, "op_pol", &plan["operations"][0], &roster);
    let hold = units
        .iter()
        .find(|u| u.role == Role::Hold)
        .expect("the hold stands");
    assert_eq!(hold.name, "WestA");
    assert!(hold.members.is_empty());
}

#[test]
fn a_hold_of_armies_in_no_group_fronts_with_its_largest_army() {
    let game = Game::new();
    game.unit("WestA", |r| r["army_group"] = json!(null));
    game.unit("WestB", |r| {
        r["army_group"] = json!(null);
        r["division_count"] = json!(30);
    });
    let plan = plan();
    let roster = game.roster.borrow().clone();
    let (units, _) = units(&State::default(), "op_pol", &plan["operations"][0], &roster);
    let hold = units
        .iter()
        .find(|u| u.role == Role::Hold)
        .expect("the hold stands");
    assert_eq!(hold.name, "WestB");
    assert!(hold.members.is_empty());
}

/// Poland's states on the g17m2 save (hoi4_states POL: id, victory points, x, z) and the centres
/// of the group's own front states (Pomerania 63, Silesia 66 and 67, Brandenburg 68).
fn poland() -> Vec<EnemyState> {
    vec![
        (10, 26.0, 3132.0, 1557.0),
        (72, 0.0, 3096.0, 1510.0),
        (85, 10.0, 3100.0, 1606.0),
        (86, 10.0, 3072.0, 1566.0),
        (87, 10.0, 3100.0, 1553.0),
        (88, 24.0, 3134.0, 1516.0),
        (89, 1.0, 3184.0, 1493.0),
        (90, 10.0, 3128.0, 1535.0),
        (91, 3.0, 3194.0, 1510.0),
        (92, 1.0, 3162.0, 1545.0),
        (93, 4.0, 3204.0, 1534.0),
        (94, 2.0, 3205.0, 1560.0),
        (95, 4.0, 3199.0, 1588.0),
        (96, 1.0, 3226.0, 1618.0),
        (97, 4.0, 3163.0, 1585.0),
        (98, 5.0, 3121.0, 1575.0),
        (762, 5.0, 3100.0, 1528.0),
        (784, 3.0, 3202.0, 1615.0),
        (807, 11.0, 3093.0, 1591.0),
    ]
}

fn germany() -> Vec<(i64, f64, f64)> {
    vec![
        (63, 3056.0, 1595.0),
        (66, 3060.0, 1544.0),
        (67, 3088.0, 1531.0),
        (68, 3042.0, 1570.0),
    ]
}

#[test]
fn the_far_line_lies_behind_the_points_that_make_the_enemy_capitulate() {
    let states: Vec<Far> = poland()
        .into_iter()
        .map(|(id, vp, x, z)| Far { id, vp, x, z })
        .collect();
    let own = germany();
    let n = own.len() as f64;
    let origin = own
        .iter()
        .fold((0.0, 0.0), |a, p| (a.0 + p.1 / n, a.1 + p.2 / n));
    // Lwow, Polesie, Nowogrodek, Vilna: the eastern border from south to north; every city
    // with points (Warsaw, Krakow, Danzig, Gdynia, Poznan, Lodz, Kielce) lies in front of it
    assert_eq!(far_line_at(origin, &states, DEEP_SHARE), [91, 94, 95, 784]);
    assert!(far_line_at(origin, &states[..1], DEEP_SHARE).is_empty());
}

fn deep_plan(replace: bool) -> Value {
    let mut plan = plan();
    plan["operations"][0]["offensive"]["deep"] = json!(true);
    plan["operations"][0]["replace_arrows"] = json!(replace);
    plan["operations"][0]["front"]["own_states"] = json!([63, 66, 67, 68]);
    plan
}

fn group_offensives(game: &Game) -> Vec<Value> {
    game.unit("Army Group 1", |r| {
        r["plan"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|o| list(o, "offensives").to_vec())
            .collect()
    })
}

#[test]
fn the_group_draws_one_offensive_at_the_far_line_and_never_a_phase_line() {
    let game = Game::new();
    *game.far.borrow_mut() = Some(poland());
    *game.own.borrow_mut() = germany();
    let plan = deep_plan(true);
    let mut state = State::default();
    let lines = burst(&mut state, &game, &plan, START);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("far line [91, 94, 95, 784]")),
        "{lines:?}"
    );
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_offensive"
        && a["army"] == json!("Army Group 1")
        && a["states"] == json!([91, 94, 95, 784])));
    assert_eq!(group_offensives(&game).len(), 1);
    game.calls.borrow_mut().clear();
    // at war, Warsaw taken (the plan's phase line would be due): no new arrow while the war moves
    for a in ["Mitte", "Sued"] {
        game.unit(a, |r| r["plan_executing"] = json!(true));
    }
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    for (day, held) in [(4, vec![86]), (8, vec![86, 807]), (12, vec![86, 807, 10])] {
        *game.held.borrow_mut() = held;
        burst(&mut state, &game, &plan, START + day * DAY);
    }
    assert!(
        !game
            .orders()
            .iter()
            .any(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Army Group 1")),
        "{:?}",
        game.orders()
    );
    assert_eq!(group_offensives(&game).len(), 1);
    assert_eq!(state.done.get("op:op_pol:line"), Some(&0));
}

#[test]
fn a_stalled_far_line_replaces_its_arrow_with_the_points_still_to_take() {
    let game = Game::new();
    *game.far.borrow_mut() = Some(poland());
    *game.own.borrow_mut() = germany();
    let plan = deep_plan(true);
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    for a in ["Mitte", "Sued"] {
        game.unit(a, |r| r["plan_executing"] = json!(true));
    }
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    *game.held.borrow_mut() = vec![807, 10];
    burst(&mut state, &game, &plan, START + 3 * DAY);
    game.calls.borrow_mut().clear();
    // nothing more taken for nine days: the front touches Poznan (86) only
    let lines = burst(&mut state, &game, &plan, START + 12 * DAY);
    assert!(lines.iter().any(|l| l.contains("[86]")), "{lines:?}");
    let sent = game.orders();
    let names: Vec<String> = sent
        .iter()
        .filter(|(_, a)| a["army"] == json!("Army Group 1"))
        .map(|(n, a)| {
            format!(
                "{n} {}",
                if a["delete_order"].is_i64() {
                    "delete"
                } else if a["clear_orders"] == json!(true) {
                    "clear"
                } else {
                    ""
                }
            )
        })
        .collect();
    assert_eq!(names[0], "hoi4_army_plan delete", "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with("clear")), "{names:?}");
    assert!(!sent
        .iter()
        .any(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Army Group 1")));
    let offs = group_offensives(&game);
    assert_eq!(offs.len(), 1, "{offs:?}");
    assert_eq!(offs[0]["target"]["states"], json!([86]));
}

#[test]
fn an_arrow_that_will_not_delete_alone_is_cleared_with_its_front_at_war_and_drawn_again() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["replace_arrows"] = json!(true);
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    for a in ["Mitte", "Sued"] {
        game.unit(a, |r| r["plan_executing"] = json!(true));
    }
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    *game.refuse_delete.borrow_mut() = true;
    game.calls.borrow_mut().clear();
    // the group's arrow points elsewhere: delete refused, then one clear, then front and arrow
    game.unit("Army Group 1", |r| {
        r["plan"][0]["offensives"] =
            json!([{"id": 7, "executing": true, "target": {"states": [90]}}])
    });
    burst(&mut state, &game, &plan, START + 2 * DAY);
    burst(&mut state, &game, &plan, START + 3 * DAY);
    let sent: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["army"] == json!("Army Group 1"))
        .map(|(n, a)| {
            if a["delete_order"].is_i64() {
                "delete".to_string()
            } else if a["clear_orders"] == json!(true) {
                "clear".to_string()
            } else {
                n.trim_start_matches("hoi4_army_").to_string()
            }
        })
        .collect();
    assert_eq!(
        sent[..4],
        ["delete", "clear", "front", "offensive"],
        "{sent:?}"
    );
    assert_eq!(group_offensives(&game).len(), 1);
}

#[test]
fn a_stalled_far_line_aims_at_one_place_not_across_the_country() {
    let at = |s: i64| -> Option<(f64, f64)> {
        poland().into_iter().find(|r| r.0 == s).map(|r| (r.2, r.3))
    };
    // b38g's last line: Danzig (10) and Volhynia and Bialystok (4 each) far apart
    assert_eq!(cluster(&[(4.0, 93), (10.0, 85), (4.0, 97)], &at), [85]);
    // Bialystok, Nowogrodek and Vilna lie together
    assert_eq!(
        cluster(&[(4.0, 97), (5.0, 95), (3.0, 784), (4.0, 93)], &at),
        [95, 97, 784]
    );
    assert!(cluster(&[], &at).is_empty());
}

#[test]
fn an_attack_that_reads_back_while_the_armour_still_marches_awaits_its_war() {
    // b38g: Panzergruppe Nord's march was never finished, the operation never read as ready
    // before the declaration's day, and the declaration's scheduling never began
    let game = Game::new();
    game.roster.borrow_mut()["armies"]
        .as_array_mut()
        .unwrap()
        .push(
            json!({"army": "Schnell", "army_group": null, "commander": "x", "plan": [],
                     "exercising": false, "division_count": 6, "states": {"66": 6}}),
        );
    let mut plan = plan();
    plan["operations"][0]["armour"] = json!("strike");
    plan["operations"][0]["formations"][2] = json!({"army": "Schnell", "role": "mobile",
        "drive": "strike", "front": {"enemy": "POL", "own_states": [67]}});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_move" && a["army"] == json!("Schnell")));
    assert!(
        !state.done.contains_key("op:op_pol:ready"),
        "the march rests"
    );
    assert!(
        !prepared_against(&state, &plan, "POL"),
        "the declaration still waits"
    );
    assert!(awaiting_war(&state), "but its scheduling begins");
    assert!(awaiting_war_on(&state, &plan, "POL"));
    // the declaration's day: the march no longer holds the war
    mark_due(&mut state, "op_pol", START + DAY);
    burst(&mut state, &game, &plan, START + DAY);
    assert!(prepared_against(&state, &plan, "POL"));
}

fn group_creates(game: &Game) -> Vec<Value> {
    game.orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_group_create")
        .map(|(_, a)| a)
        .collect()
}

#[test]
fn with_regroup_at_war_an_army_outside_the_group_joins_it_while_the_country_fights_elsewhere() {
    // Germany stays at war with Britain after Poland: without the key the armies outside the
    // group never join it for the next operation
    let mut plan = plan();
    plan["operations"][1]["execute_on"] = json!("at_war_with:SOV");
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!("Army Group 2"));
    *game.enemies.borrow_mut() = vec!["ENG"];
    let mut state = State {
        war_active: true,
        ..State::default()
    };
    burst(&mut state, &game, &plan, START);
    assert!(group_creates(&game).is_empty(), "off by default");
    plan["operations"][0]["regroup_at_war"] = json!(true);
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!("Army Group 2"));
    *game.enemies.borrow_mut() = vec!["ENG"];
    let mut state = State {
        war_active: true,
        ..State::default()
    };
    burst(&mut state, &game, &plan, START);
    assert_eq!(
        group_creates(&game).first(),
        Some(&json!({"armies": ["Mitte", "Sued"]})),
        "an army in another group joins too"
    );
    // never while the operation's own enemy is at war with us
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!(null));
    *game.enemies.borrow_mut() = vec!["POL"];
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(group_creates(&game).is_empty());
}

#[test]
fn s1936_before_its_war_an_operations_line_army_in_another_group_joins_the_operations_group() {
    // S1936 (11 Dec 2026, read of 1940.05.07): the structure step had grouped op_poland's Mitte
    // Brandenburg into Army Group 2 with four other armies; Armee Sued stood in Army Group 1.
    // Only an army in NO group counted as outside, so no regroup was ever ordered and the
    // operation went to war on 06.22 under two marshals and two fronts.
    let plan = plan();
    let game = Game::new();
    game.unit("Sued", |r| r["army_group"] = json!("Army Group 2"));
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert_eq!(
        group_creates(&game).first(),
        Some(&json!({"armies": ["Mitte", "Sued"]})),
        "{:?}",
        game.orders()
    );
}

#[test]
fn a_regroup_at_war_never_takes_an_army_in_contact_with_an_enemy() {
    let mut plan = plan();
    plan["operations"][0]["regroup_at_war"] = json!(true);
    plan["operations"][1]["execute_on"] = json!("at_war_with:SOV");
    let game = Game::new();
    // Sued stands on the French border while France is at war with us
    game.unit("Sued", |r| {
        r["army_group"] = json!(null);
        r["states"] = json!({"28": 20, "42": 4});
    });
    *game.enemies.borrow_mut() = vec!["FRA"];
    let mut state = State {
        war_active: true,
        ..State::default()
    };
    burst(&mut state, &game, &plan, START);
    assert!(group_creates(&game).is_empty(), "{:?}", game.orders());
    // an army another running operation owns is never moved either
    let mut state = State::default();
    state.op_owned.insert("Sued".into(), "op_other".into());
    assert!(owned_elsewhere(&state, "op_pol", "Sued"));
    assert!(!owned_elsewhere(&state, "op_other", "Sued"));
}

fn reserve_plan() -> Value {
    let mut plan = plan();
    plan["operations"][0]["reserve_orders"] = json!(true);
    plan["operations"][0]["reserve"] = json!([{"army": "Other", "station": 55,
        "release_when": "at_war_with:POL", "to": "operation", "divisions": {"inf": 24}}]);
    plan
}

#[test]
fn a_reserve_marches_to_its_station_then_holds_it_and_is_released_into_the_group() {
    let plan = reserve_plan();
    let game = Game::new();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let moves: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_move")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(moves, [json!({"army": "Other", "state_id": 55})]);
    assert_eq!(
        state.op_owned.get("Other").map(String::as_str),
        Some("op_pol")
    );
    // at its station: an area defence of the station, once
    game.unit("Other", |r| r["states"] = json!({"55": 24}));
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 3 * DAY);
    let held: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_area_defense")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(held, [json!({"army": "Other", "states": [55]})]);
    game.unit("Other", |r| r["defensive_orders"] = json!(1));
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 5 * DAY);
    assert!(game.orders().is_empty(), "{:?}", game.orders());
    // released: its standing order is cleared
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + 6 * DAY);
    assert!(game.orders().iter().any(
        |(n, a)| n == "hoi4_army_plan" && a == &json!({"army": "Other", "clear_orders": true})
    ));
    assert!(state.done.contains_key("op:op_pol:rel:Other"));
}

#[test]
fn a_reserve_with_a_fallback_line_holds_it_and_one_released_in_peace_joins_the_group() {
    let mut plan = reserve_plan();
    plan["operations"][0]["reserve"][0]["fallback"] = json!([50, 55]);
    let game = Game::new();
    game.unit("Other", |r| r["states"] = json!({"55": 24}));
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_fallback"
            && a == &json!({"army": "Other", "states": [50, 55]})));
    // released before the war: the group is formed again with it
    plan["operations"][0]["reserve"][0]["release_when"] = json!("");
    let game = Game::new();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert_eq!(
        group_creates(&game).first(),
        Some(&json!({"armies": ["Mitte", "Sued", "Other"]})),
        "{:?}",
        game.orders()
    );
    // without the key a reserve row is text
    let mut plan = reserve_plan();
    plan["operations"][0]["reserve_orders"] = json!(false);
    let game = Game::new();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(!game
        .orders()
        .iter()
        .any(|(_, a)| a["army"] == json!("Other")));
}

#[test]
fn the_end_of_an_operation_redeploys_its_rows_whole_armies_unless_in_contact() {
    let mut plan = plan();
    plan["operations"][0]["redeploy"] = json!([{"army": "Mitte", "state": 55},
        {"army": "WestA", "state": 42}, {"army": "Sued", "state": 61}]);
    let game = Game::new();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    // WestA already stands in 42; Sued stands on the French border while France fights on
    game.unit("WestA", |r| r["states"] = json!({"42": 24}));
    game.unit("Sued", |r| r["states"] = json!({"28": 24}));
    game.unit("Mitte", |r| {
        r["plan"] = json!([{"kind": "front", "offensives": []}])
    });
    game.calls.borrow_mut().clear();
    *game.enemies.borrow_mut() = vec!["FRA"];
    burst(&mut state, &game, &plan, START + 30 * DAY);
    let sent: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(_, a)| ["Mitte", "WestA", "Sued"].contains(&text(&a["army"])))
        .collect();
    assert_eq!(
        sent,
        [
            (
                "hoi4_army_plan".to_string(),
                json!({"army": "Mitte", "clear_orders": true})
            ),
            (
                "hoi4_army_move".to_string(),
                json!({"army": "Mitte", "state_id": 55})
            ),
        ]
    );
    assert!(state.done.contains_key("op:op_pol:end"));
}

fn split_plan() -> Value {
    json!({"war": {}, "operations": [
        {"id": "op_pol", "enemies": ["POL"], "prepare_from": "", "execute_on": "at_war_with:POL",
         "group": "ag", "group_cap": 3,
         "front": {"enemy": "POL", "own_states": [1, 2, 3, 4]},
         "offensive": {"axis": [2, 86, 10], "target_line": [85, 86, 10, 88]},
         "formations": [
            {"army": "Mitte", "role": "line"}, {"army": "Sued", "role": "line"},
            {"army": "Nord", "role": "line"}, {"army": "Panzer", "role": "line"}]}]})
}

fn split_game() -> Game {
    let game = Game::new();
    for (army, s) in [
        ("Mitte", "1"),
        ("Sued", "2"),
        ("Nord", "3"),
        ("Panzer", "4"),
    ] {
        game.unit(army, |r| r["states"] = json!({s: 24}));
    }
    *game.own.borrow_mut() = vec![
        (1, 0.0, 0.0),
        (2, 0.0, 10.0),
        (3, 0.0, 20.0),
        (4, 0.0, 30.0),
    ];
    *game.far.borrow_mut() = Some(vec![
        (85, 10.0, 10.0, 0.0),
        (86, 10.0, 10.0, 10.0),
        (10, 10.0, 10.0, 20.0),
        (88, 10.0, 10.0, 30.0),
    ]);
    game
}

#[test]
fn more_line_armies_than_the_group_cap_fight_in_two_groups_each_on_its_own_piece() {
    let game = split_game();
    let plan = split_plan();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let sent = game.orders();
    let groups: Vec<&Value> = sent
        .iter()
        .filter(|(n, _)| n == "hoi4_army_group_create")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(groups, [&json!({"armies": ["Mitte", "Sued"]})], "{sent:?}");
    let fronts: Vec<&Value> = sent
        .iter()
        .filter(|(n, _)| n == "hoi4_army_front")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        fronts,
        [
            &json!({"army": "Army Group 3", "state_id": 86, "from_states": [1, 2]}),
            &json!({"army": "Army Group 1", "state_id": 86, "from_states": [3, 4]}),
        ],
        "one front per group, each on its own states"
    );
    let arrows: Vec<(String, Value)> = sent
        .iter()
        .filter(|(n, _)| n == "hoi4_army_offensive")
        .map(|(_, a)| (text(&a["army"]).to_string(), a["states"].clone()))
        .collect();
    assert_eq!(
        arrows,
        [
            ("Army Group 3".to_string(), json!([85, 86])),
            ("Army Group 1".to_string(), json!([10, 88])),
        ]
    );
    // idempotent
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + DAY);
    assert!(game.orders().is_empty(), "{:?}", game.orders());
    // both groups execute on the war
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + 2 * DAY);
    let executed: Vec<String> = game
        .orders()
        .iter()
        .filter(|(_, a)| a["execute"] == json!(true))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert_eq!(executed, ["Army Group 3", "Army Group 1"]);
}

#[test]
fn without_the_group_cap_or_within_it_the_operation_keeps_one_group() {
    let game = split_game();
    let mut plan = split_plan();
    plan["operations"][0]["group_cap"] = json!(4);
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let sent = game.orders();
    assert!(!sent.iter().any(|(n, _)| n == "hoi4_army_group_create"));
    let fronts: Vec<&Value> = sent
        .iter()
        .filter(|(n, _)| n == "hoi4_army_front")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(fronts, [&json!({"army": "Army Group 1", "state_id": 86})]);
}

#[test]
fn a_group_without_a_field_marshal_gets_the_first_free_name_of_marshals() {
    let game = split_game();
    let mut plan = split_plan();
    plan["operations"][0]["marshals"] = json!(["Bock", "Rundstedt"]);
    game.unit("Army Group 1", |r| r["field_marshal"] = json!("Bock"));
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let given: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_commander")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        given,
        [json!({"army": "Army Group 3", "general": "Rundstedt"})]
    );
}

#[test]
fn a_new_group_takes_a_free_field_marshal_before_a_named_general_is_promoted() {
    // owner, 23 Nov 2026: Germany has enough field marshals; promotion only when none is free
    let game = split_game();
    let mut plan = split_plan();
    plan["operations"][0]["marshals"] = json!(["Bock", "Hoepner"]);
    game.unit("Army Group 1", |r| r["field_marshal"] = json!("Bock"));
    *game.commanders.borrow_mut() = json!({"commanders": [
        {"name": "Hoepner", "assigned_to": null, "available": true,
         "listed_in_panel_or_assigned": true, "promotion_needed_for_group": true, "skill": 4},
        {"name": "Leeb", "assigned_to": null, "available": true,
         "listed_in_panel_or_assigned": true, "promotion_needed_for_group": false, "skill": 3}]});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let given: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_commander")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(given, [json!({"army": "Army Group 3", "general": "Leeb"})]);
}

#[test]
fn a_plan_click_off_the_border_gives_way_to_a_border_state() {
    let st = State::default();
    let front = json!({"enemy": "BEL", "own_states": [51, 42], "click_state": 980});
    let u = unit("Army Group 2".into(), Role::Group, &front, &json!({}));
    let wars = json!({"borders": [
        {"neighbour_tag": "BEL", "neighbour_states": [34, 6], "own_border_states": [51]},
        {"neighbour_tag": "HOL", "neighbour_states": [7], "own_border_states": [36]}
    ]});
    assert_eq!(click_state(&st, &wars, &u), Some(34));
    let on = json!({"enemy": "BEL", "own_states": [51], "click_state": 6});
    let u = unit("Army Group 2".into(), Role::Group, &on, &json!({}));
    assert_eq!(click_state(&st, &wars, &u), Some(6));
    // no border read: the plan's click stands
    let u = unit("Army Group 2".into(), Role::Group, &front, &json!({}));
    assert_eq!(click_state(&st, &json!({}), &u), Some(980));
}

#[test]
fn a_strike_formation_marches_while_only_a_holds_enemy_is_at_war() {
    // g17n and w42s (23 Nov 2026): the Westwall hold faces France, at war since September 1939;
    // counted as the operation's war, no march went out and the armour stood in the East
    let game = Game::new();
    *game.enemies.borrow_mut() = vec!["FRA"];
    let mut plan = plan();
    plan["operations"][0]["formations"][2]["drive"] = json!("strike");
    let mut state = State::default();
    game.unit("Panzer", |r| r["states"] = json!({"71": 24}));
    burst(&mut state, &game, &plan, START);
    let marches: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, a)| n == "hoi4_army_move" && a["army"] == json!("Panzer"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(marches, [json!({"army": "Panzer", "state_id": 67})]);
}

#[test]
fn a_side_on_its_own_countrys_border_is_clicked_plainly() {
    let mut u = unit(
        "Army Group 3".into(),
        Role::Group,
        &json!({"enemy": "HOL", "own_states": [56, 57]}),
        &json!({}),
    );
    u.side = Some(true);
    assert_eq!(
        front_args(&u, 35, true),
        json!({"army": "Army Group 3", "state_id": 35, "from_states": [56, 57]})
    );
    u.own_enemy = true;
    assert_eq!(
        front_args(&u, 35, true),
        json!({"army": "Army Group 3", "state_id": 35})
    );
}

#[test]
fn a_wing_on_one_own_state_draws_that_states_border_only() {
    let u = unit(
        "Armee Pommern".into(),
        Role::Wing,
        &json!({"enemy": "BEL", "own_states": [51]}),
        &json!({}),
    );
    assert_eq!(
        front_args(&u, 980, true),
        json!({"army": "Armee Pommern", "state_id": 980, "from_state": 51})
    );
    assert_eq!(
        front_args(&u, 980, false),
        json!({"army": "Armee Pommern", "state_id": 980})
    );
}

#[test]
fn the_sides_once_recorded_stay_while_the_armies_walk() {
    let mut state = State::default();
    for (s, p) in [(56, (2930.0, 1575.0)), (42, (2919.0, 1511.0))] {
        state.centers.insert(s, p);
    }
    let op =
        json!({"id": "op_w", "group_cap": 2, "front": {"enemy": "BEL", "own_states": [56, 42]}});
    let lines: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
    for (n, side) in [("A", 1), ("B", 2), ("C", 1), ("D", 2)] {
        state.done.insert(format!("op:op_w:side:{n}"), side);
    }
    let (_, low, high) = split_parts(&state, &op, &json!({"armies": []}), &lines).unwrap();
    assert_eq!(low, ["A", "C"]);
    assert_eq!(high, ["B", "D"]);
}

#[test]
fn a_sides_front_off_its_own_piece_is_cleared_and_drawn_again() {
    let game = Game::new();
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([{"kind": "front", "id": 9, "divisions": 30,
            "line": {"states": [42, 51]}, "offensives": []}])
    });
    let mut u = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "HOL", "own_states": [56, 57], "click_state": 35}),
        &json!({"target_line": [7]}),
    );
    u.side = Some(true);
    u.own_enemy = true;
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    let line = reconcile(
        &mut state,
        &game,
        "op_w",
        &u,
        &[7],
        &roster,
        &json!({}),
        "l",
        START,
        true,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("off its own piece"), "{line}");
    assert_eq!(
        game.orders().last().unwrap().1,
        json!({"army": "Army Group 1", "clear_orders": true})
    );
}

#[test]
fn an_enemy_left_with_a_remnant_hands_its_units_on_and_the_operation_waits_for_the_next_war() {
    // w42g2 (23 Nov 2026): the Netherlands kept Suriname and Curacao (2 of 91 points), stayed at
    // war, and the group and the armour kept attacking Dutch Brabant, already ours, for 15 days
    // after Belgium was declared
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["enemies"] = json!(["POL", "LIT"]);
    let mut state = State::default();
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START);
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key(&key("op_pol", "fought:POL")));
    // Poland holds one point of a hundred, across the sea: out of this operation
    *game.pol_rows.borrow_mut() = Some(json!([
        {"state_id": 10, "controller": "GER", "victory_points": [
            {"province": 1, "victory_points": 99.0, "controller": "GER"}]},
        {"state_id": 300, "controller": "POL", "victory_points": [
            {"province": 2, "victory_points": 1.0, "controller": "POL"}]}]));
    // a remnant on our border fights on: not out, but beaten (the armour goes on, w47c1)
    burst(&mut state, &game, &plan, START + 2 * DAY);
    assert!(!state.done.contains_key(&key("op_pol", "out:POL")));
    assert!(state.done.contains_key(&key("op_pol", "beaten:POL")));
    // across the sea: out
    *game.pol_border.borrow_mut() = false;
    burst(&mut state, &game, &plan, START + 3 * DAY);
    assert!(state.done.contains_key(&key("op_pol", "out:POL")));
    assert!(
        !state.done.contains_key(&key("op_pol", "end")),
        "Lithuania is not fought yet: the operation goes on"
    );
    // Lithuania declared, fought, then out: the operation ends
    *game.enemies.borrow_mut() = vec!["POL", "LIT"];
    burst(&mut state, &game, &plan, START + 4 * DAY);
    assert!(state.done.contains_key(&key("op_pol", "fought:LIT")));
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + 6 * DAY);
    assert!(state.done.contains_key(&key("op_pol", "end")));
}

#[test]
fn at_war_a_mobile_army_fronts_from_the_border_state_it_stands_in() {
    // w43r1 (23 Nov 2026): each Panzergruppe's plain-click front took the whole Belgian border
    let roster = json!({"armies": [{"army": "Panzer", "states": {"35": 12, "7": 3, "51": 0}}]});
    let wars = json!({"borders": [
        {"neighbour_tag": "BEL", "neighbour_states": [6, 977], "own_border_states": [35, 51, 42]},
        {"neighbour_tag": "FRA", "neighbour_states": [28], "own_border_states": [7, 42]}]});
    assert_eq!(
        standing_border_state(&roster, &wars, "BEL", "Panzer"),
        Some(35)
    );
    assert_eq!(
        standing_border_state(&roster, &wars, "FRA", "Panzer"),
        Some(7)
    );
    assert_eq!(standing_border_state(&roster, &wars, "LUX", "Panzer"), None);
}

#[test]
fn a_reserve_standing_on_a_holds_border_joins_that_holds_front() {
    let game = Game::new();
    let op = json!({"id": "op_pol", "reserve_orders": true,
        "holds": [{"id": "west", "facing": ["FRA"], "armies": [{"army": "WestA"}], "states": [42],
                   "click_state": 28}],
        "reserve": [{"army": "Other", "station": 55}]});
    game.unit("Other", |r| r["states"] = json!({"42": 20}));
    let roster = game.roster.borrow().clone();
    let wars = json!({"wars": {"enemies": ["FRA"]},
        "borders": [{"neighbour_tag": "FRA", "neighbour_states": [28], "own_border_states": [42]}]});
    let mut state = State::default();
    let line = reserves(
        &mut state, &game, "op_pol", &op, None, &roster, &wars, "l", START,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("joins its front"), "{line}");
    let fronts: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, _)| n == "hoi4_army_front")
        .map(|(_, a)| a)
        .collect();
    assert_eq!(fronts, vec![json!({"army": "Other", "state_id": 28})]);
}

#[test]
fn in_peace_a_stroke_that_will_not_draw_is_drawn_one_state_at_a_time_from_the_click() {
    // w43a1 (23 Nov 2026): a front with no arrow gains no planning; the armour's strokes were
    // refused four times in peace and the Panzergruppen attacked with planning 0
    let game = Game::new();
    *game.refuse_multi.borrow_mut() = true;
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Panzer", "role": "mobile",
        "front": {"enemy": "POL", "own_states": [67], "click_state": 86},
        "offensive": {"axis": [67, 86, 10], "target_line": [10, 92]}});
    let mut state = State::default();
    for h in 0..6 {
        burst(&mut state, &game, &plan, START + h * 3);
    }
    assert_eq!(
        state.done.get(&key("op_pol", "one:Panzer:10-92")),
        Some(&86)
    );
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_offensive"
        && a["army"] == json!("Panzer")
        && a["state_id"] == json!(86)
        && a.get("states").is_none()));
}

#[test]
fn in_peace_a_mobile_army_whose_front_stands_off_its_start_state_is_drawn_again() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Panzer", "role": "mobile",
        "front": {"enemy": "POL", "own_states": [67], "click_state": 86},
        "offensive": {"axis": [67, 86], "target_line": [86]}});
    game.unit("Panzer", |r| {
        r["army_group"] = Value::Null;
        r["plan"] = json!([{"kind": "front", "executing": false, "offensives": [],
                            "line": {"states": [51]}}])
    });
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_plan"
        && a["army"] == json!("Panzer")
        && a["clear_orders"] == json!(true)));
}

#[test]
fn a_reserve_left_on_its_groups_front_is_cleared_and_marches_back_from_the_border() {
    let game = Game::new();
    let op = json!({"id": "op_pol", "reserve_orders": true,
        "reserve": [{"army": "Other", "station": 55}]});
    game.unit("Other", |r| {
        r["states"] = json!({"42": 20});
        r["army_group"] = json!("Group");
        r["plan"] = json!([{"kind": "front", "executing": false, "offensives": [],
                            "line": {"states": [42]}}]);
    });
    let roster = game.roster.borrow().clone();
    let wars = json!({"wars": {"enemies": ["FRA"]},
        "borders": [{"neighbour_tag": "FRA", "neighbour_states": [28], "own_border_states": [42]}]});
    let mut state = State::default();
    let line = reserves(
        &mut state, &game, "op_pol", &op, None, &roster, &wars, "l", START,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("clear its orders"), "{line}");
    let line = reserves(
        &mut state,
        &game,
        "op_pol",
        &op,
        None,
        &roster,
        &wars,
        "l",
        START + 1,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("marches to its station 55"), "{line}");
    let orders = game.orders();
    assert!(orders.iter().any(|(n, a)| n == "hoi4_army_plan"
        && a["army"] == json!("Other")
        && a["clear_orders"] == json!(true)));
    assert!(orders
        .iter()
        .any(|(n, a)| n == "hoi4_army_move" && a["state_id"] == json!(55)));
}

#[test]
fn a_reserve_inside_the_operations_group_is_left_out_when_the_group_is_formed_again() {
    // w43n1 (23 Nov 2026): the reserve's own orders cleared and its march read back, its
    // divisions stayed on the group's front: only a group of the line armies frees it
    let mut plan = plan();
    plan["operations"][0]["regroup_at_war"] = json!(true);
    plan["operations"][0]["reserve_orders"] = json!(true);
    plan["operations"][0]["formations"] =
        json!([{"army": "Mitte", "role": "line"}, {"army": "Nord", "role": "line"}]);
    plan["operations"][0]["reserve"] = json!([{"army": "Sued", "station": 55}]);
    let game = Game::new();
    *game.enemies.borrow_mut() = vec!["ENG"];
    let mut state = State {
        war_active: true,
        ..State::default()
    };
    burst(&mut state, &game, &plan, START);
    // the reserve stays out; Panzer, standing in the group and named by nothing, commits with
    // the line armies (THE GROUP COMMITS WHOLE)
    assert_eq!(
        group_creates(&game).first(),
        Some(&json!({"armies": ["Mitte", "Nord", "Panzer"]}))
    );
}

/// A supply read: (province, state, supply, demand, [(division id, army, organisation)]).
type SupplyRow<'a> = (i64, i64, f64, f64, Vec<(&'a str, &'a str, f64)>);

fn supply_read(rows: &[SupplyRow<'_>]) -> Value {
    let mut provinces = Vec::new();
    let mut divisions = Vec::new();
    for (p, s, sup, dem, divs) in rows {
        provinces.push(
            json!({"province_id": p, "state_id": s, "divisions": divs.len(),
            "division_ids": divs.iter().map(|d| d.0).collect::<Vec<_>>(),
            "supply": sup, "demand": dem, "headroom": sup - dem}),
        );
        for (id, army, org) in divs {
            divisions.push(
                json!({"id": id, "army": army, "province_id": p, "state_id": s,
                "organisation": org}),
            );
        }
    }
    json!({"provinces": provinces, "divisions": divisions})
}

fn ids(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i:02}")).collect()
}

#[test]
fn a_province_carries_what_its_supply_feeds_and_never_more_than_the_battle_width() {
    // w43n1 (1 July 1940): 28 divisions draw 33.0 where province 9444 gives 3.4
    // (fed at half supply: 28 x 3.4 / 16.5)
    assert_eq!(stack_carry(28, 3.4, 33.0, STACK_MAX), 5);
    // fed in full but a battle takes no more than STACK_MAX
    assert_eq!(stack_carry(12, 30.0, 12.0, STACK_MAX), STACK_MAX);
    // starving: still one
    assert_eq!(stack_carry(3, 0.0, 9.0, STACK_MAX), 1);
    let a = ids("a", 12);
    let b = ids("b", 3);
    let mut divs: Vec<(&str, &str, f64)> = a.iter().map(|d| (d.as_str(), "Mitte", 50.0)).collect();
    // the most worn are taken first
    divs[0].2 = 10.0;
    divs[1].2 = 12.0;
    let read = supply_read(&[
        (9444, 980, 4.0, 12.0, divs),
        (
            6500,
            35,
            9.0,
            3.0,
            b.iter().map(|d| (d.as_str(), "Sued", 50.0)).collect(),
        ),
        // a stack of another army is not the operation's
        (
            11,
            64,
            1.0,
            9.0,
            vec![("x1", "Home", 50.0), ("x2", "Home", 50.0)],
        ),
    ]);
    let line: HashSet<String> = ["Mitte".to_string(), "Sued".to_string()].into();
    let seen = stack_read(&read, &line, &line, STACK_MAX);
    // 9444 starves (a third of its need) and carries 8 of 12 at half supply: 4 over; 6500
    // carries 11 (the width) and holds 3: room 8
    assert_eq!(seen.total, 4);
    assert_eq!(seen.room, 8);
    assert_eq!(seen.top, (12, 9444, 8));
    assert_eq!(seen.surplus.len(), 1);
    assert_eq!(seen.surplus[0].0, "Mitte");
    assert_eq!(seen.surplus[0].1.len(), 4);
    assert_eq!(
        &seen.surplus[0].1[..2],
        &["a00".to_string(), "a01".to_string()]
    );
}

#[test]
fn an_overstacked_line_forms_a_second_echelon_on_an_empty_border_state_and_feeds_it_forward() {
    let game = Game::new();
    let a = ids("a", 20);
    game.unit("Mitte", |r| {
        r["plan"] = json!([]);
        r["division_count"] = json!(20);
        r["states"] = json!({"980": 20});
    });
    let mut divs: Vec<(&str, &str, f64)> = a.iter().map(|d| (d.as_str(), "Mitte", 50.0)).collect();
    divs[5].2 = 5.0;
    *game.supply.borrow_mut() = Some(supply_read(&[(9444, 980, 4.0, 20.0, divs)]));
    // the mock's detach moves the ids of `divs` into the new army
    *game.divs.borrow_mut() = a
        .iter()
        .map(|d| (d.clone(), "Mitte".to_string(), "Inf".to_string()))
        .collect();
    let op = json!({"id": "op_low", "enemies": ["BEL"], "stacking": {"thin_at_war": true},
        "refine_days": 1});
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let wars = json!({"wars": {"enemies": ["BEL"]},
        "borders": [{"neighbour_tag": "BEL", "neighbour_states": [6],
                     "own_border_states": [980, 51, 36], "uncovered_own_border_states": [51]}]});
    let plan = json!({"war": {"me": "GER"}});
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    // before the attack executes nothing is read (the assembly stacks are not the front's)
    assert!(stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START - DAY
    )
    .unwrap()
    .is_none());
    assert!(game.calls.borrow().is_empty());
    state.done.insert(key("op_low", "exec"), START - DAY);
    // first read: seen once, nothing moves
    let first = stacking(
        &mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap();
    assert!(first.is_none(), "{first:?}");
    // second read half a day later: over the carry at half supply, half the stack at most, a
    // third of the army (6) at once, most worn first
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY / 2,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("second echelon Army 9"), "{line}");
    let det = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .unwrap();
    let moved = strings(&det.1, "divisions");
    assert_eq!(moved.len(), 6);
    assert_eq!(moved[0], "a05");
    assert_eq!(
        state.layout.get("echelon:op_low:Mitte").map(String::as_str),
        Some("Army 9")
    );
    // the echelon is the operation's (no other step orders it)
    let full_plan = json!({"operations": [op.clone()]});
    let roster = game.roster.borrow().clone();
    assert!(owned_names(&state, &full_plan, &op, &roster).contains(&"Army 9".to_string()));
    // it takes a real order: an area defence of the border state no division holds
    game.unit("Army 9", |r| {
        r["division_count"] = json!(6);
        r["states"] = json!({"980": 6});
    });
    game.unit("Mitte", |r| r["division_count"] = json!(14));
    let roster = game.roster.borrow().clone();
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("holds its station 51"), "{line}");
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_area_defense"
            && a["army"] == json!("Army 9")
            && a["states"] == json!([51])));
    // provinces taken: the line spread over six provinces with room for the echelon
    game.unit(
        "Army 9",
        |r| r["plan"] = json!([{"kind": "area_defense", "executing": false, "offensives": []}]),
    );
    let roster = game.roster.borrow().clone();
    let spread: Vec<SupplyRow<'_>> = (0..6)
        .map(|i| {
            (
                100 + i as i64,
                980,
                20.0,
                1.0,
                vec![(["b0", "b1", "b2", "b3", "b4", "b5"][i], "Mitte", 50.0)],
            )
        })
        .collect();
    *game.supply.borrow_mut() = Some(supply_read(&spread));
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + 2 * DAY,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("fed forward into Mitte"), "{line}");
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_merge"
        && a["source"] == json!("Army 9")
        && a["target"] == json!("Mitte")));
    assert!(!state.layout.contains_key("echelon:op_low:Mitte"));
}

#[test]
fn stacking_off_sends_nothing() {
    let game = Game::new();
    let op = json!({"id": "op_low", "enemies": ["BEL"], "stacking": false});
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    let r = stacking(
        &mut state,
        &game,
        &json!({}),
        "op_low",
        &op,
        &units,
        &roster,
        &json!({}),
        "l",
        START,
    )
    .unwrap();
    assert!(r.is_none());
    assert!(game.calls.borrow().is_empty());
}

#[test]
fn a_reserve_left_on_its_old_groups_front_has_that_front_cleared_once() {
    // w43o1 (23 Nov 2026): the group formed again from Mitte and Nord as Army Group 3; Armee Süd
    // stayed in Army Group 1, whose old front kept 11 of its divisions in Friesland 36
    let game = Game::new();
    let op = json!({"id": "op_low", "reserve_orders": true,
        "reserve": [{"army": "Sued", "station": 55}]});
    game.unit("Sued", |r| {
        r["states"] = json!({"36": 20});
        r["division_count"] = json!(20);
    });
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([{"kind": "front", "executing": false, "offensives": []}])
    });
    let roster = game.roster.borrow().clone();
    let wars = json!({"wars": {"enemies": ["HOL"]}, "borders": []});
    let mut state = State::default();
    let line = reserves(
        &mut state,
        &game,
        "op_low",
        &op,
        Some("Army Group 3"),
        &roster,
        &wars,
        "l",
        START,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("clear Army Group 1"), "{line}");
    // once: the next call goes on with the reserve's own march
    game.unit("Army Group 1", |r| r["plan"] = json!([]));
    let roster = game.roster.borrow().clone();
    let line = reserves(
        &mut state,
        &game,
        "op_low",
        &op,
        Some("Army Group 3"),
        &roster,
        &wars,
        "l",
        START + 1,
    )
    .unwrap()
    .unwrap();
    assert!(!line.contains("clear Army Group 1"), "{line}");
}

#[test]
fn only_standing_infantry_of_the_line_goes_back_never_the_armour_or_its_sector() {
    let mut read = supply_read(&[
        (
            9522,
            51,
            4.0,
            24.0,
            vec![
                ("m1", "Mitte", 20.0),
                ("m2", "Mitte", 30.0),
                ("m3", "Mitte", 40.0),
                ("m4", "Mitte", 50.0),
                ("m5", "Mitte", 55.0),
                ("m6", "Mitte", 60.0),
            ],
        ),
        // the armour's state: the breakthrough sector keeps its weight
        (
            7000,
            56,
            2.0,
            24.0,
            vec![
                ("p1", "Panzer", 10.0),
                ("n1", "Mitte", 10.0),
                ("n2", "Mitte", 10.0),
                ("n3", "Mitte", 10.0),
                ("n4", "Mitte", 10.0),
                ("n5", "Mitte", 10.0),
            ],
        ),
    ]);
    // m1 attacks (it heads for its battle): it is never taken out of it
    read["divisions"][0]["heading_province"] = json!(6500);
    let line: HashSet<String> = ["Mitte".to_string(), "Panzer".to_string()].into();
    let pick: HashSet<String> = ["Mitte".to_string()].into();
    let seen = stack_read(&read, &line, &pick, STACK_MAX);
    // 9522 starves (a sixth of its need), carries 2 of 6: 4 over, half the stack (3) at most, the
    // standing m2..m4 most worn first; nothing from the armour's state 56
    assert_eq!(seen.total, 3);
    assert_eq!(
        seen.surplus,
        vec![(
            "Mitte".to_string(),
            vec!["m2".to_string(), "m3".to_string(), "m4".to_string()]
        )]
    );
}

/// Luxembourg as the province graph reads it (w46d1, live): two forest provinces; from Moselland
/// 42 one border over the Sauer (small river) and one dry, from the Belgian Ardennes 980 dry.
fn lux_graph() -> Value {
    json!({"provinces": [
        {"province": 6583, "state_id": 8, "terrain": "forest", "attack_modifier": -0.15,
         "forts_in_history": [],
         "borders": [{"province": 9418, "river": null, "river_share": 0.0},
                     {"province": 9575, "river": "small", "river_share": 1.0, "river_attack_penalty": -0.3},
                     {"province": 11435, "river": null, "river_share": 0.0}]},
        {"province": 11435, "state_id": 42, "terrain": "hills", "attack_modifier": -0.25, "borders": []},
        {"province": 9575, "state_id": 42, "terrain": "hills", "attack_modifier": -0.25, "borders": []},
        {"province": 9418, "state_id": 980, "terrain": "forest", "attack_modifier": -0.15, "borders": []}]})
}

#[test]
fn a_crossing_counts_the_river_the_ground_and_the_forts() {
    let ways = crossings(&lux_graph(), &[8], &[42]);
    assert_eq!(ways.len(), 2);
    let over = ways.iter().find(|w| w.1 == 9575).unwrap();
    assert!((over.2 - -0.45).abs() < 1e-9, "{over:?}");
    let dry = ways.iter().find(|w| w.1 == 11435).unwrap();
    assert!((dry.2 - -0.15).abs() < 1e-9, "{dry:?}");
    assert!(over.3.contains("small river"), "{over:?}");
    let fort =
        json!({"attack_modifier": 0.0, "forts_in_history": [{"building": "bunker", "level": 2}]});
    assert!((crossing_penalty(&fort, &json!({})) - -0.3).abs() < 1e-9);
}

#[test]
fn a_guarded_wing_never_attacks_alone_and_never_waits_forever() {
    let game = Game::new();
    *game.graph.borrow_mut() = Some(lux_graph());
    game.unit("Nord", |r| r["division_count"] = json!(7));
    game.unit("Mitte", |r| r["plan_executing"] = json!(false));
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_low", "war": "w", "enemies": ["BEL"]},
        {"id": "op_lux", "war": "w", "enemies": ["LUX"], "assault_guard": "odds"}]});
    let op = plan["operations"][1].clone();
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "LUX".into();
    u.line = vec![8];
    let wars = |french: i64| {
        json!({"wars": {"enemies": ["LUX", "FRA"]}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42],
         "neighbour_divisions_in_border_states": 1, "hostile_divisions_in_border_states": french}]})
    };
    let mut state = State::default();
    state.op_owned.insert("Mitte".into(), "op_low".into());
    let guarded = |state: &mut State, french: i64, at: GameHour| {
        let roster = game.roster.borrow().clone();
        assert_guard(state, &game, &plan, &op, &u, &roster, &wars(french), at)
    };
    // one French division, a dry way in, but no attack of the war executes: never alone
    assert!(guarded(&mut state, 1, START));
    let note = state.op_notes["op_lux:guard:Nord"].clone();
    assert!(note.contains("never alone"), "{note}");
    // the group's attack on Belgium executes: from its own border alone it still holds
    game.unit("Mitte", |r| r["plan_executing"] = json!(true));
    assert!(guarded(&mut state, 1, START + DAY));
    let note = state.op_notes["op_lux:guard:Nord"].clone();
    assert!(
        note.contains("joint attack of Mitte") && note.contains("no second direction"),
        "{note}"
    );
    // three weeks of the joint attack: it attacks when the odds allow an assault (7 against 1)...
    assert!(!guarded(&mut state, 1, START + 23 * DAY));
    // ...never 7 against fifteen French (w47c1: 17.4k lost to none)
    assert!(guarded(&mut state, 15, START + 25 * DAY));
    assert!(
        state.op_notes["op_lux:guard:Nord"].contains("waits for a second direction or the odds")
    );
    // a second direction (the Belgian Ardennes taken): it attacks with the joint attack at once
    let mut fresh = State::default();
    fresh.op_owned.insert("Mitte".into(), "op_low".into());
    assert!(guarded(&mut fresh, 4, START));
    let roster = game.roster.borrow().clone();
    let two = json!({"wars": {"enemies": ["LUX", "FRA"]}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42, 980],
         "neighbour_divisions_in_border_states": 1, "hostile_divisions_in_border_states": 4}]});
    assert!(!assert_guard(
        &mut fresh,
        &game,
        &plan,
        &op,
        &u,
        &roster,
        &two,
        START + DAY
    ));
    assert!(fresh.op_notes["op_lux:guard:Nord"].contains("second direction from state(s) [980]"));
    // armour is never held
    let mut panzer = u.clone();
    panzer.spear = true;
    let roster = game.roster.borrow().clone();
    assert!(!assault_guarded(
        &mut fresh,
        &game,
        &plan,
        "op_lux",
        &op,
        &panzer,
        &roster,
        &wars(15),
        &[],
        START + 2 * DAY
    ));
}

#[test]
fn a_wing_attacks_at_once_in_one_blow_with_the_armour_into_the_same_state() {
    // w47r1 (23 Nov 2026): Armee West Süd held ten days behind Panzergruppe Ost's attack on
    // Luxembourg; the owner: Luxembourg is taken in the opening, never by a weak wing alone
    let game = Game::new();
    *game.graph.borrow_mut() = Some(lux_graph());
    game.unit("Nord", |r| r["division_count"] = json!(7));
    game.unit("Panzer", |r| {
        r["division_count"] = json!(9);
        r["plan_executing"] = json!(true);
        r["plan"] = json!([{"kind": "front", "executing": true,
            "offensives": [{"target_states": [8], "executing": true}]}]);
    });
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_lux", "war": "w", "enemies": ["LUX"], "assault_guard": "odds"}]});
    let op = plan["operations"][0].clone();
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "LUX".into();
    u.line = vec![8];
    let wars = |french: i64| {
        json!({"wars": {"enemies": ["LUX", "FRA"]}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42],
         "neighbour_divisions_in_border_states": 1, "hostile_divisions_in_border_states": french}]})
    };
    let mut state = State::default();
    state.op_owned.insert("Panzer".into(), "op_lux".into());
    let roster = game.roster.borrow().clone();
    // 7 + 9 against 4: one blow at once
    assert!(!assert_guard(
        &mut state,
        &game,
        &plan,
        &op,
        &u,
        &roster,
        &wars(4),
        START
    ));
    assert!(state.op_notes["op_lux:guard:Nord"].contains("one blow with Panzer"));
    // 16 against 10: still never a weak attack
    let mut later = State::default();
    later.op_owned.insert("Panzer".into(), "op_lux".into());
    assert!(assert_guard(
        &mut later,
        &game,
        &plan,
        &op,
        &u,
        &roster,
        &wars(10),
        START
    ));
}

#[test]
fn a_group_as_the_wing_counts_its_member_armies_divisions() {
    // w189a: "Army Group 1 (0 divisions) ATTACKS": the group's own row holds no divisions, they
    // stand in its armies; with the odds on, a group read 0 and never made the blow it could
    let game = Game::new();
    *game.graph.borrow_mut() = Some(lux_graph());
    game.unit("WestA", |r| r["division_count"] = json!(6));
    game.unit("WestB", |r| r["division_count"] = json!(6));
    game.unit("Panzer", |r| {
        r["division_count"] = json!(2);
        r["plan_executing"] = json!(true);
        r["plan"] = json!([{"kind": "front", "executing": true,
            "offensives": [{"target_states": [8], "executing": true}]}]);
    });
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_lux", "war": "w", "enemies": ["LUX"], "assault_guard": "odds"}]});
    let op = plan["operations"][0].clone();
    let mut u = unit(
        "Army Group 2".into(),
        Role::Wing,
        &Value::Null,
        &Value::Null,
    );
    u.enemy = "LUX".into();
    u.line = vec![8];
    let wars = json!({"wars": {"enemies": ["LUX", "FRA"]}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42],
         "neighbour_divisions_in_border_states": 1, "hostile_divisions_in_border_states": 4}]});
    let mut state = State::default();
    state.op_owned.insert("Panzer".into(), "op_lux".into());
    let roster = game.roster.borrow().clone();
    // 6 + 6 of the group and 2 of the armour against 4: one blow
    assert!(!assert_guard(
        &mut state, &game, &plan, &op, &u, &roster, &wars, START
    ));
    let note = &state.op_notes["op_lux:guard:Army Group 2"];
    assert!(note.contains("(12 divisions)"), "{note}");
    assert!(
        note.contains("one blow with Panzer (14 divisions together)"),
        "{note}"
    );
}

#[allow(clippy::too_many_arguments)]
fn assert_guard(
    state: &mut State,
    game: &Game,
    plan: &Value,
    op: &Value,
    u: &Unit,
    roster: &Value,
    wars: &Value,
    at: GameHour,
) -> bool {
    assault_guarded(state, game, plan, "op_lux", op, u, roster, wars, &[], at)
}

#[test]
fn a_reserve_released_at_war_goes_forward_in_parts_into_the_line_army_with_room() {
    // w46c1: Armee Süd (20) was released while the war ran and stood at its station all war
    let game = Game::new();
    for (name, n) in [("Mitte", 14), ("Sued", 20)] {
        game.unit(name, |r| {
            r["division_count"] = json!(n);
            r["plan"] = json!([]);
        });
    }
    game.unit("Sued", |r| r["army_group"] = Value::Null);
    let s_ids = ids("s", 20);
    let mut rows: Vec<SupplyRow<'_>> = (0..7)
        .map(|i| {
            (
                100 + i as i64,
                35,
                20.0,
                1.0,
                vec![(["m0", "m1", "m2", "m3", "m4", "m5", "m6"][i], "Mitte", 50.0)],
            )
        })
        .collect();
    rows.push((
        900,
        55,
        50.0,
        20.0,
        s_ids.iter().map(|d| (d.as_str(), "Sued", 60.0)).collect(),
    ));
    *game.supply.borrow_mut() = Some(supply_read(&rows));
    let op = json!({"id": "op_low", "enemies": ["HOL"], "reserve_orders": true,
        "reserve": [{"army": "Sued", "station": 55, "to": "operation"}]});
    let mut grp = unit(
        "Army Group 1".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    grp.members = vec!["Mitte".into()];
    let units = vec![grp];
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - DAY);
    state.done.insert(key("op_low", "rel:Sued"), START - DAY);
    let roster = game.roster.borrow().clone();
    let wars = json!({"wars": {"enemies": ["HOL"]}, "borders": []});
    let line = stacking(
        &mut state,
        &game,
        &json!({"war": {"me": "GER"}}),
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START,
    )
    .unwrap()
    .unwrap();
    assert!(
        line.contains("echelon Sued fed forward into Mitte"),
        "{line}"
    );
    // Mitte takes 10 more (to 24): ten of Sued's divisions, never a merge of all 20
    let det = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_detach" && a["into"] == json!("Mitte"))
        .unwrap();
    assert_eq!(strings(&det.1, "divisions").len(), 10);
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_merge"));
}

#[test]
fn the_armour_of_an_enemy_out_joins_the_groups_enemy_the_wing_goes_to_the_next() {
    // w53a: Panzergruppe Ost took Luxembourg and went alone at Belgium while the group's
    // attack on Holland stalled without it
    let mk = |name: &str, role: Role, enemy: &str| {
        let mut u = unit(
            name.into(),
            role,
            &json!({"enemy": enemy, "own_states": [42], "click_state": 8}),
            &json!({}),
        );
        u.enemy = enemy.into();
        u
    };
    let mut units = vec![
        mk("Army Group 1", Role::Group, "HOL"),
        mk("Panzer Ost", Role::Mobile, "LUX"),
        mk("West Sued", Role::Wing, "LUX"),
    ];
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    hand_over_out(&mut units, &s(&["LUX"]), &[], &s(&["BEL", "HOL"]), "BEL");
    assert_eq!(units[1].enemy, "HOL", "the armour joins the group's enemy");
    assert_eq!(
        units[2].enemy, "BEL",
        "the wing goes to the next enemy at war"
    );
    // the group's enemy beaten: the armour goes on to the next
    let mut units = vec![
        mk("Army Group 1", Role::Group, "HOL"),
        mk("Panzer Ost", Role::Mobile, "LUX"),
    ];
    hand_over_out(
        &mut units,
        &s(&["LUX"]),
        &s(&["HOL"]),
        &s(&["BEL", "HOL"]),
        "BEL",
    );
    assert_eq!(units[1].enemy, "BEL");
}

#[test]
fn an_owned_army_over_its_limit_may_give_its_excess_away_and_nothing_else() {
    // s55a (23 Nov 2026): Armee West Nord held 35 divisions the whole war, every split refused
    let owned: HashMap<String, String> =
        [("Armee West Nord".to_string(), "op_lowlands".to_string())].into();
    let mut over = json!({"army": "Armee West Nord", "count": 11, "over_limit": true});
    assert_eq!(guard(&owned, "hoi4_army_split", &mut over), None);
    assert!(
        over.get("over_limit").is_none(),
        "the marker never reaches the tool"
    );
    let mut plain = json!({"army": "Armee West Nord", "count": 11});
    assert!(guard(&owned, "hoi4_army_split", &mut plain).is_some());
    // with nothing owned the marker is still taken off
    let mut free = json!({"army": "Army 3", "count": 2, "over_limit": true});
    assert_eq!(guard(&HashMap::new(), "hoi4_army_split", &mut free), None);
    assert!(free.get("over_limit").is_none());
}

struct Roster;
impl Tools for Roster {
    fn call(&self, name: &str, _args: &Value) -> Result<Value> {
        Ok(match name {
            "hoi4_armies" => json!({"armies": [
                {"army": "Army 2", "division_count": 9},
                {"army": "Army 9", "division_count": 3}]}),
            _ => json!({}),
        })
    }
}

#[test]
fn a_role_formed_in_the_same_paused_hour_becomes_the_operations_at_once() {
    // s7m: Panzergruppe Nord formed after the first ownership read of the paused setup hour, an
    // idle hold sent it back, its march never ended and the declaration waited
    let plan =
        json!({"operations": [{"id": "op_pol", "formations": [{"army": "Nord"}, {"army": "Pz"}]}]});
    let mut state = State::default();
    state.done.insert(key("op_pol", "prep"), START);
    state.layout.insert("Nord".into(), "Army 2".into());
    refresh(&mut state, &Roster, &plan, START);
    assert!(state.op_owned.contains_key("Army 2"));
    assert!(!state.op_owned.contains_key("Army 9"));
    state.layout.insert("Pz".into(), "Army 9".into());
    refresh(&mut state, &Roster, &plan, START);
    assert_eq!(
        state.op_owned.get("Army 9").map(String::as_str),
        Some("op_pol")
    );
}

/// The Poland plan with the armour on its spearhead (axis 67-87-10), at war, prepared.
fn spear_at_war() -> (Game, Value, State) {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["formations"][2] = json!({"army": "Panzer", "role": "mobile",
        "drive": "strike", "front": {"enemy": "POL", "own_states": [67], "click_state": 87},
        "offensive": {"axis": [67, 87, 10], "target_line": [87, 10, 92]}});
    let mut state = State::default();
    game.unit("Panzer", |r| r["states"] = json!({"67": 12}));
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    game.calls.borrow_mut().clear();
    (game, plan, state)
}

#[test]
fn at_war_a_spearhead_whose_line_moved_loses_only_its_arrow_never_its_front() {
    // t1939j (24 Nov 2026): each new line cleared Panzergruppe Ost's orders; the front would not
    // draw again where the army stood and it fought without an order for weeks
    let (game, plan, mut state) = spear_at_war();
    *game.held.borrow_mut() = vec![87, 10];
    for hour in 0..6 {
        burst(&mut state, &game, &plan, START + 2 * DAY + hour * 3);
    }
    let panzer: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(_, a)| a["army"] == json!("Panzer"))
        .collect();
    assert!(
        !panzer.iter().any(|(_, a)| a["clear_orders"] == json!(true)),
        "{panzer:?}"
    );
    let delete = panzer
        .iter()
        .position(|(_, a)| a["delete_order"].is_i64())
        .expect("the old arrow deleted alone");
    assert!(
        panzer[delete..]
            .iter()
            .any(|(n, a)| n == "hoi4_army_offensive" && a["spearhead"] == json!(true)),
        "a new spearhead on the standing front: {panzer:?}"
    );
    assert!(has_front(&game.roster.borrow(), "Panzer"));
}

#[test]
fn at_war_a_refused_segment_front_gives_way_to_the_plain_click_in_the_same_call() {
    let (game, plan, mut state) = spear_at_war();
    *game.own_border.borrow_mut() = vec![67];
    *game.refuse_segment.borrow_mut() = true;
    game.unit("Panzer", |r| r["plan"] = json!([]));
    let lines = burst(&mut state, &game, &plan, START + 3 * DAY);
    let fronts: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Panzer"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(fronts.len(), 2, "{fronts:?}");
    assert!(fronts[0]["from_state"].is_i64());
    assert!(fronts[1].get("from_state").is_none());
    assert!(has_front(&game.roster.borrow(), "Panzer"), "{lines:?}");
    // the next loss: the plain click straight away, no segment again in this operation
    game.calls.borrow_mut().clear();
    game.unit("Panzer", |r| r["plan"] = json!([]));
    burst(&mut state, &game, &plan, START + 4 * DAY);
    let fronts: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Panzer"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(fronts.len(), 1, "{fronts:?}");
    assert!(fronts[0].get("from_state").is_none());
}

#[test]
fn a_front_the_game_keeps_removing_is_drawn_again_every_time() {
    // the draws are counted per click only while no front reads back: eight losses, eight fronts
    let (game, plan, mut state) = spear_at_war();
    for loss in 0..8 {
        game.unit("Panzer", |r| r["plan"] = json!([]));
        burst(&mut state, &game, &plan, START + (3 + loss) * DAY);
        assert!(
            has_front(&game.roster.borrow(), "Panzer"),
            "loss {loss}: {:?}",
            state.op_notes
        );
    }
}

/// t1939k (24 Nov 2026): the handover draws the fronts of the next operation's orderless
/// holds, mobile and wing armies first (holds ahead), never one that has an order or is not on
/// the map, and never a group or line army (the group's front carries those).
#[test]
fn handover_draws_orderless_own_front_armies_first() {
    let f = json!({"enemy": "HOL", "own_states": [57], "click_state": 36});
    let o = json!({"target_line": [35, 7]});
    let units = vec![
        unit("Panzer".into(), Role::Mobile, &f, &o),
        unit("Nord".into(), Role::Wing, &f, &o),
        unit("WestA".into(), Role::Hold, &f, &o),
        unit("Mitte".into(), Role::Line, &f, &o),
        unit("Army Group 1".into(), Role::Group, &f, &o),
        unit("Gone".into(), Role::Wing, &f, &o),
    ];
    let roster = json!({"armies": [
        {"army": "Panzer", "plan": []},
        {"army": "Nord", "plan": [{"kind": "front"}]},
        {"army": "WestA", "plan": []},
        {"army": "Mitte", "plan": []}],
        "army_groups": [{"army_group": "Army Group 1", "plan": []}]});
    let names: Vec<&str> = orderless_first(&units, &roster)
        .iter()
        .map(|u| u.name.as_str())
        .collect();
    assert_eq!(names, vec!["WestA", "Panzer"]);
}

// THE WEST (engineer 88): width, axis, commands, planning, pockets, opening

/// One graph row as hoi4_province_graph gives it.
fn graph_row(p: i64, state: i64, terrain: &str, borders: &[(i64, f64)]) -> Value {
    let (w, sw, atk, mv) = match terrain {
        "forest" => (60.0, 30.0, -0.15, 1.5),
        _ => (70.0, 35.0, 0.0, 1.0),
    };
    json!({"province": p, "state_id": state, "terrain": terrain, "combat_width": w,
           "combat_support_width": sw, "attack_modifier": atk, "movement_cost": mv,
           "forts_in_history": [],
           "borders": borders.iter().map(|(q, r)| if *r < 0.0 {
               json!({"province": q, "river": "large", "river_share": 1.0, "river_attack_penalty": r})
           } else {
               json!({"province": q, "river": null, "river_share": 0.0})
           }).collect::<Vec<_>>()})
}

#[test]
fn by_width_a_front_province_keeps_what_its_battles_take_and_the_battle_reserve_goes_back() {
    let game = Game::new();
    let a = ids("a", 12);
    game.unit("Mitte", |r| {
        r["plan"] = json!([]);
        r["division_count"] = json!(14);
        r["states"] = json!({"51": 14});
    });
    // twelve standing in province 1 (fed in full) against one forest province of Belgium;
    // two more wait in the reserve of the battle for it
    let mut read = supply_read(&[(
        1,
        51,
        30.0,
        12.0,
        a.iter().map(|d| (d.as_str(), "Mitte", 50.0)).collect(),
    )]);
    for d in read["divisions"].as_array_mut().unwrap() {
        d["template"] = json!("Inf");
    }
    read["divisions"].as_array_mut().unwrap().extend([
        json!({"id": "r1", "army": "Mitte", "template": "Inf", "province_id": 2,
                        "state_id": 51, "organisation": 40.0, "heading_province": 10}),
        json!({"id": "r2", "army": "Mitte", "template": "Inf", "province_id": 2,
                        "state_id": 51, "organisation": 45.0, "heading_province": 10}),
    ]);
    *game.supply.borrow_mut() = Some(read);
    *game.templates.borrow_mut() =
        Some(json!({"templates": [{"template": "Inf", "totals": {"width": 24.0}}]}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(1, 51, "plains", &[(10, 0.0), (2, 0.0)]),
        graph_row(2, 51, "plains", &[(1, 0.0)]),
        graph_row(10, 980, "forest", &[(1, 0.0)])]}));
    *game.battles.borrow_mut() = Some(json!({"list": [{"province": 10, "our_side": "attacker",
        "attacker": {"engaged": 3, "reserve": 2, "reserve_divisions": [
            {"id": "r1", "org": 40.0}, {"id": "r2", "org": 45.0}]}}]}));
    *game.divs.borrow_mut() = a
        .iter()
        .chain(["r1".to_string(), "r2".to_string()].iter())
        .map(|d| (d.clone(), "Mitte".to_string(), "Inf".to_string()))
        .collect();
    let wars = json!({"wars": {"enemies": ["BEL"]},
        "borders": [{"neighbour_tag": "BEL", "neighbour_states": [980],
                     "own_border_states": [51, 36], "uncovered_own_border_states": [36]}]});
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let plan = json!({"war": {"me": "GER"}});
    let roster = game.roster.borrow().clone();
    // without the key: twelve in a province the supply feeds is one over STACK_MAX, no echelon
    let op = json!({"id": "op_low", "enemies": ["BEL"]});
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - DAY);
    for t in [START, START + DAY] {
        assert!(
            stacking(&mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", t)
                .unwrap()
                .is_none()
        );
    }
    // by width: the forest takes three 24-wide divisions from one side; nine stand over it
    // (half the stack moves at most: six) and the battle's two waiting divisions go back too
    let op = json!({"id": "op_low", "enemies": ["BEL"],
        "stacking": {"by_width": true, "thin_at_war": true}});
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - DAY);
    assert!(
        stacking(&mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", START)
            .unwrap()
            .is_none()
    );
    let note = state.op_notes["op_low:width"].clone();
    assert!(note.contains("take 3 line divisions"), "{note}");
    assert!(note.contains("1: 12 of 3"), "{note}");
    assert!(note.contains("2 waiting beyond the width"), "{note}");
    game.calls.borrow_mut().clear();
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY,
    )
    .unwrap()
    .expect("an echelon");
    let detach = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .expect("detach");
    // a third of the 14-division army at once
    assert_eq!(detach.1["divisions"].as_array().unwrap().len(), 4, "{line}");
}

#[test]
fn a_province_cap_by_width_thins_the_armours_sector_only_past_its_battles() {
    let divs: Vec<String> = ids("m", 8);
    let mut rows: Vec<(&str, &str, f64)> =
        divs.iter().map(|d| (d.as_str(), "Mitte", 50.0)).collect();
    rows.push(("p1", "Panzer", 60.0));
    let read = supply_read(&[(7000, 56, 30.0, 9.0, rows)]);
    let line: HashSet<String> = ["Mitte".to_string(), "Panzer".to_string()].into();
    let pick: HashSet<String> = ["Mitte".to_string()].into();
    // the armour's state keeps its weight without the width
    assert_eq!(stack_read(&read, &line, &pick, STACK_MAX).total, 0);
    // its battles take 5: four of the infantry go back (half the stack at most)
    let caps: HashMap<i64, i64> = [(7000, 5)].into();
    let seen = stack_read_caps(&read, &line, &pick, STACK_MAX, &caps, true);
    assert_eq!(seen.total, 4);
    // within its cap nothing moves
    let caps: HashMap<i64, i64> = [(7000, 9)].into();
    assert_eq!(
        stack_read_caps(&read, &line, &pick, STACK_MAX, &caps, true).total,
        0
    );
}

fn spear_at_war_by_command() -> (Game, Value, State) {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["orders_by"] = json!("command");
    plan["operations"][0]["formations"][2] = json!({"army": "Panzer", "role": "mobile",
        "drive": "strike", "front": {"enemy": "POL", "own_states": [67], "click_state": 87},
        "offensive": {"axis": [67, 87, 10], "target_line": [87, 10, 92]}});
    let mut state = State::default();
    game.unit("Panzer", |r| r["states"] = json!({"67": 12}));
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    game.calls.borrow_mut().clear();
    (game, plan, state)
}

#[test]
fn by_command_a_spearhead_whose_line_moved_gets_a_new_path_on_the_same_order() {
    let (game, plan, mut state) = spear_at_war_by_command();
    let mut rows = Vec::new();
    for s in [85, 86, 87, 88, 10, 92] {
        rows.push(graph_row(s * 10, s, "plains", &[(s * 10 + 1, 0.0)]));
        rows.push(graph_row(s * 10 + 1, s, "plains", &[(s * 10, 0.0)]));
    }
    *game.graph.borrow_mut() = Some(json!({"provinces": rows}));
    *game.held.borrow_mut() = vec![87, 10];
    for hour in 0..6 {
        burst(&mut state, &game, &plan, START + 2 * DAY + hour * 3);
    }
    let panzer: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(_, a)| a["army"] == json!("Panzer"))
        .collect();
    assert!(
        !panzer
            .iter()
            .any(|(_, a)| a["delete_order"].is_i64() || a["clear_orders"] == json!(true)),
        "{panzer:?}"
    );
    let repath = panzer
        .iter()
        .find(|(n, a)| n == "hoi4_army_offensive" && a["replace_order"].is_i64())
        .expect("a new path on the standing order");
    assert_eq!(repath.1["spearhead"], json!(true));
    assert!(!repath.1["target_provinces"].as_array().unwrap().is_empty());
    // the fronts of the prepare went out with the in-process arguments
    let game2 = Game::new();
    let mut plan2 = plan.clone();
    plan2["operations"][0]["orders_by"] = json!("command");
    let mut state2 = State::default();
    burst(&mut state2, &game2, &plan2, START);
    let group = game2
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Army Group 1"))
        .expect("the group's front");
    assert_eq!(group.1["against"], json!("POL"));
    assert_eq!(group.1["own_states"], json!([66, 67]));
}

#[test]
fn planning_gate_holds_the_ready_until_the_bonus_is_built_or_the_date_forces_it() {
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let roster = |p: f64| json!({"armies": [{"army": "Mitte", "division_count": 10, "planning": {"mean": p}}]});
    let op = json!({"planning_gate": true});
    let mut state = State::default();
    // no key: nothing held
    assert!(planning_held(&mut state, "o", &json!({}), &units, &roster(0.0), START).is_none());
    let held = planning_held(&mut state, "o", &op, &units, &roster(0.10), START);
    assert!(held.unwrap().contains("planning 0.10"));
    // rising: still held a day later
    assert!(planning_held(&mut state, "o", &op, &units, &roster(0.14), START + DAY).is_some());
    // built to 0.9 of the cap: ready
    assert!(planning_held(&mut state, "o", &op, &units, &roster(0.28), START + 2 * DAY).is_none());
    // a plateau a game day long below the cap counts as the cap (doctrines, no HQ), and the note
    // says the value it went with (J2o: op_france 0.296 from 04.01, held to the leg's end)
    let mut state = State::default();
    assert!(planning_held(&mut state, "o", &op, &units, &roster(0.2), START).is_some());
    assert!(planning_held(&mut state, "o", &op, &units, &roster(0.2), START + DAY).is_none());
    assert!(state.op_notes["o:planning_went"].contains("goes with planning 0.20 (not risen since"));
    // a dated declaration waits at most max_wait_days past its date, and only for a value it can
    // reach at 0.02 a day within them
    let mut state = State::default();
    mark_due(&mut state, "o", START);
    let op = json!({"planning_gate": {"max_wait_days": 3}});
    let mut p = 0.20;
    for d in 0..3 {
        p += 0.02;
        let note = planning_held(&mut state, "o", &op, &units, &roster(p), START + d * DAY);
        assert!(note.is_some_and(|n| n.contains("days past its date")));
    }
    assert!(planning_held(&mut state, "o", &op, &units, &roster(0.26), START + 3 * DAY).is_none());
    let mut state = State::default();
    mark_due(&mut state, "o", START);
    assert!(planning_held(&mut state, "o", &op, &units, &roster(0.03), START).is_none());
    assert!(state.op_notes["o:planning_went"].contains("cannot reach the wanted value"));
}

#[test]
fn two_spearheads_are_painted_to_a_pockets_neck_and_hold_the_closed_ring() {
    let game = Game::new();
    for (name, main) in [("Panzer", 67), ("Sued", 66)] {
        game.unit(name, |r| r["main_state"] = json!(main));
    }
    // a neck state without a victory point is a pocket for the spearheads
    *game.pockets.borrow_mut() = json!({"pockets": [
        {"already_cut_off": false, "pincer_ready": true, "capital_inside": false,
         "neck_states": [{"state_id": 87}], "pocket_states": [{"state_id": 86}]}]});
    let mut state = State::default();
    for (s, p) in [(87, (10.0, 0.0)), (67, (12.0, 0.0)), (66, (9.0, 0.0))] {
        state.centers.insert(s, p);
    }
    let f = json!({"enemy": "POL", "own_states": [67]});
    let o = json!({"target_line": [10]});
    let mut units = vec![
        unit("Panzer".into(), Role::Mobile, &f, &o),
        unit("Sued".into(), Role::Mobile, &f, &o),
    ];
    for u in units.iter_mut() {
        u.spear = true;
    }
    let plan = json!({"war": {"me": "GER"}});
    let roster = game.roster.borrow().clone();
    let enemies = vec!["POL".to_string()];
    let op = json!({"id": "op", "spear_pockets": true});
    // off without the key
    let mut off = units.clone();
    spear_pockets(
        &mut state,
        &game,
        &plan,
        &json!({}),
        &mut off,
        &roster,
        &enemies,
        &enemies,
        START,
    )
    .unwrap();
    assert_eq!(off[0].line, vec![10]);
    spear_pockets(
        &mut state, &game, &plan, &op, &mut units, &roster, &enemies, &enemies, START,
    )
    .unwrap();
    assert!(
        units.iter().all(|u| u.line == vec![87] && !u.ring),
        "{units:?}"
    );
    // the neck taken: the arms hold the ring
    game.held.borrow_mut().push(87);
    let mut units2: Vec<Unit> = units.clone();
    spear_pockets(
        &mut state,
        &game,
        &plan,
        &op,
        &mut units2,
        &roster,
        &enemies,
        &enemies,
        START + DAY,
    )
    .unwrap();
    assert!(units2.iter().all(|u| u.ring));
}

#[test]
fn a_pocket_arm_goes_to_the_neck_its_spearhead_had_given_up_and_keeps_it_past_the_strike_days() {
    // w92c (28 Nov 2026, Holland): Army 7 left state 35 to the infantry (10 days on its
    // spearhead) 51 hours before the pocket "Army 9 and Army 7 meet in state 35 to cut off [36]"
    // (Friesland); Army 7's line [35] was filtered out by that skip, it went on elsewhere, and the
    // neck was given up after 6 days with one arm
    let game = Game::new();
    for (name, main) in [("Army 9", 67), ("Army 7", 66)] {
        game.roster.borrow_mut()["armies"]
            .as_array_mut()
            .unwrap()
            .push(json!({"army": name, "division_count": 8, "main_state": main}));
    }
    *game.pockets.borrow_mut() = json!({"pockets": [
        {"already_cut_off": false, "pincer_ready": true, "capital_inside": false,
         "neck_states": [{"state_id": 35}], "pocket_states": [{"state_id": 36}]}]});
    let mut state = State::default();
    for (s, p) in [
        (35, (10.0, 0.0)),
        (36, (10.0, 5.0)),
        (67, (12.0, 0.0)),
        (66, (8.0, 0.0)),
    ] {
        state.centers.insert(s, p);
    }
    state
        .done
        .insert(key("op", "spearskip:Army 7:35"), START - 51);
    let f = json!({"enemy": "POL", "own_states": [67]});
    let o = json!({"target_line": [7]});
    let mut units = vec![
        unit("Army 9".into(), Role::Mobile, &f, &o),
        unit("Army 7".into(), Role::Mobile, &f, &o),
    ];
    for u in units.iter_mut() {
        u.spear = true;
    }
    let plan = json!({"war": {"me": "GER"}});
    let roster = game.roster.borrow().clone();
    let enemies = vec!["POL".to_string()];
    let op = json!({"id": "op", "spear_pockets": true});
    spear_pockets(
        &mut state, &game, &plan, &op, &mut units, &roster, &enemies, &enemies, START,
    )
    .unwrap();
    assert!(state.op_notes["pocket"].contains("meet in state 35"));
    // both arms are painted to the neck, the one that had given it up included, and they keep it
    // past STRIKE_MAX_DAYS (the pocket's own limit decides)
    for t in [START, START + 11 * DAY] {
        for u in &units {
            let line = spear_line(&mut state, "op", &roster, u, "GER", &game, &[7], t);
            assert_eq!(line, vec![35], "{} at {t}", u.name);
        }
    }
    assert!(!state.done.contains_key(&key("op", "spearskip:Army 9:35")));
    // the pocket over: the old skip stands again for Army 7
    state.done.retain(|k, _| !k.starts_with("pocket:"));
    let line = spear_line(
        &mut state,
        "op",
        &roster,
        &units[1],
        "GER",
        &game,
        &[7],
        START + 12 * DAY,
    );
    assert_ne!(line, vec![35]);
}

#[test]
fn the_axis_by_terrain_is_chosen_once_round_the_forest_behind_the_river() {
    let game = Game::new();
    *game.pol_rows.borrow_mut() = Some(json!([
        {"state_id": 200, "controller": "POL", "buildings": {"infrastructure": 3}},
        {"state_id": 201, "controller": "POL", "buildings": {"infrastructure": 3}},
        {"state_id": 300, "controller": "POL", "buildings": {"infrastructure": 3},
         "victory_points_total": 20}]));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(1, 67, "plains", &[(11, -0.6), (12, 0.0)]),
        graph_row(11, 200, "forest", &[(1, -0.6), (21, 0.0)]),
        graph_row(21, 300, "forest", &[(11, 0.0)]),
        graph_row(12, 200, "plains", &[(1, 0.0), (22, 0.0)]),
        graph_row(22, 201, "plains", &[(12, 0.0), (23, 0.0)]),
        graph_row(23, 300, "plains", &[(22, 0.0)])]}));
    let op = json!({"id": "op", "enemies": ["POL"], "formations": [
        {"army": "Panzer", "role": "mobile", "drive": "strike",
         "front": {"enemy": "POL", "own_states": [67]},
         "offensive": {"axis_by": "terrain", "axis": [67, 200, 300], "target_line": [300]}}]});
    let plan = json!({"war": {"me": "GER"}, "operations": [op.clone()]});
    let wars = json!({"borders": []});
    let mut state = State::default();
    plan_axes(&mut state, &game, &plan, "op", &op, &wars, START);
    let f = &op["formations"][0];
    assert_eq!(stored_axis(&state, "op", f, &op), Some(vec![200, 201, 300]));
    assert_eq!(
        stored_axis_provinces(&state, "op", f),
        vec![(12, 200), (22, 201), (23, 300)]
    );
    assert!(state.op_notes["op:axis:Panzer"].contains("[200, 201, 300]"));
    // stated once: a later read does not choose again
    game.calls.borrow_mut().clear();
    plan_axes(&mut state, &game, &plan, "op", &op, &wars, START + 2 * DAY);
    assert!(game.calls.borrow().is_empty());
    // the spearhead takes it as its line, with the provinces for the commands
    let roster = game.roster.borrow().clone();
    let (units, _) = units(&state, "op", &op, &roster);
    let pz = units.iter().find(|u| u.name == "Panzer").unwrap();
    assert!(pz.spear);
    assert_eq!(pz.line, vec![200, 201, 300]);
    assert_eq!(command_provinces(&game, pz, &[201, 300]), vec![22, 23]);
}

#[test]
fn the_opening_sends_an_echelon_to_a_small_enemy_short_of_force_or_past_its_deadline() {
    let game = Game::new();
    game.unit("Nord", |r| {
        r["division_count"] = json!(3);
        r["division_limit"] = json!(24);
    });
    game.roster.borrow_mut()["armies"]
        .as_array_mut()
        .unwrap()
        .push(json!({"army": "Army 9", "army_group": null, "plan": [], "division_count": 4}));
    let f = json!({"enemy": "LUX", "own_states": [42]});
    let units = vec![unit(
        "Nord".into(),
        Role::Wing,
        &f,
        &json!({"target_line": [8]}),
    )];
    let wars = json!({"borders": [{"neighbour_tag": "LUX", "neighbour_states": [8],
        "hostile_divisions_in_border_states": 3}]});
    let op = json!({"id": "op", "opening": {"deadline_days": {"LUX": 4}, "ratio": 2}});
    let at_war = vec!["LUX".to_string()];
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    // no echelon yet: noted, nothing sent
    assert!(
        opening(&mut state, &game, "op", &op, &units, &roster, &wars, &at_war, "l", START)
            .unwrap()
            .is_none()
    );
    assert!(state.op_notes["op:opening:LUX"].contains("no second echelon"));
    state
        .layout
        .insert("echelon:op:Mitte".into(), "Army 9".into());
    let line = opening(
        &mut state, &game, "op", &op, &units, &roster, &wars, &at_war, "l", START,
    )
    .unwrap()
    .expect("sent");
    assert!(line.contains("Army 9 joins Nord"), "{line}");
    let merge = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_merge")
        .unwrap();
    assert_eq!(merge.1, json!({"source": "Army 9", "target": "Nord"}));
    // strong enough and inside the deadline: nothing
    let wars =
        json!({"borders": [{"neighbour_tag": "LUX", "hostile_divisions_in_border_states": 1}]});
    let mut state = State::default();
    state
        .layout
        .insert("echelon:op:Mitte".into(), "Army 9".into());
    assert!(
        opening(&mut state, &game, "op", &op, &units, &roster, &wars, &at_war, "l", START)
            .unwrap()
            .is_none()
    );
    // past the deadline with the enemy still in the war: sent
    assert!(opening(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &wars,
        &at_war,
        "l",
        START + 5 * DAY
    )
    .unwrap()
    .is_some());
}

/// The supply-only stack read (no width caps).
/// The war reading of `stack_read_mode` (no peace rule).
fn stack_read_caps(
    read: &Value,
    line: &HashSet<String>,
    pick: &HashSet<String>,
    max: i64,
    caps: &HashMap<i64, i64>,
    by_width: bool,
) -> StackRead {
    stack_read_mode(
        read,
        line,
        pick,
        &HashSet::new(),
        max,
        caps,
        by_width,
        false,
    )
}

fn stack_read(read: &Value, line: &HashSet<String>, pick: &HashSet<String>, max: i64) -> StackRead {
    stack_read_caps(read, line, pick, max, &HashMap::new(), false)
}

// ---- engineer 91 (t1939n, the West): commitment, arrows that execute, the echelon's general ----

#[test]
fn the_groups_other_armies_are_owned_and_fight_on_its_front() {
    // t1939n: Armee Süd stood in Army Group 2 on an area defence the whole West war
    let game = Game::new();
    game.roster.borrow_mut()["armies"]
        .as_array_mut()
        .unwrap()
        .push(
            json!({"army": "Extra", "army_group": "Army Group 1", "commander": "x",
                     "plan": [{"kind": "area_defense", "executing": false, "offensives": []}],
                     "defensive_orders": 1, "exercising": false, "division_count": 15}),
        );
    let plan = plan();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert_eq!(
        state.op_owned.get("Extra").map(String::as_str),
        Some("op_pol")
    );
    assert!(
        game.orders()
            .iter()
            .any(|(n, a)| n == "hoi4_army_plan"
                && a == &json!({"army": "Extra", "clear_orders": true})),
        "{:?}",
        game.orders()
    );
    // at war it is given an order of its own again: cleared once, so the group front carries it
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key("op:op_pol:exec"));
    game.unit(
        "Extra",
        |r| r["plan"] = json!([{"kind": "area_defense", "executing": false, "offensives": []}]),
    );
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 2 * DAY);
    let clears = |game: &Game| {
        game.orders()
            .iter()
            .filter(|(n, a)| {
                n == "hoi4_army_plan" && a == &json!({"army": "Extra", "clear_orders": true})
            })
            .count()
    };
    assert_eq!(clears(&game), 1);
    game.unit(
        "Extra",
        |r| r["plan"] = json!([{"kind": "area_defense", "executing": false, "offensives": []}]),
    );
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 3 * DAY);
    assert_eq!(clears(&game), 0, "once at war, never a loop");
    // the units of the operation hold it as a line army; an army the operation names stays itself
    let roster = game.roster.borrow().clone();
    let (units, group) = units(&state, "op_pol", &plan["operations"][0], &roster);
    assert_eq!(group.as_deref(), Some("Army Group 1"));
    assert!(units
        .iter()
        .any(|u| u.name == "Extra" && u.role == Role::Line));
    assert_eq!(units.iter().filter(|u| u.name == "Panzer").count(), 1);
}

#[test]
fn at_war_an_arrow_that_holds_divisions_and_does_not_execute_is_executed() {
    // t1939n: Army Group 2's front read executing while its 37 divisions stood on arrows that did not
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key("op:op_pol:exec"));
    let stuck = || {
        json!([{"kind": "front", "executing": true, "offensives": [
            {"id": 5, "executing": true, "divisions": 0, "target": {"states": [85, 86, 10, 88]}},
            {"id": 7, "executing": false, "divisions": 30, "target": {"states": [977]}}]}])
    };
    game.unit("Army Group 1", |r| r["plan"] = stuck());
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + 2 * DAY);
    let group: Vec<Value> = game
        .orders()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_plan" && a["army"] == json!("Army Group 1"))
        .map(|(_, a)| a["execute"].clone())
        .collect();
    assert_eq!(group, [json!(false), json!(true)], "stop, then execute");
    // an attacker still standing a day on is named in the notes; executing again clears them
    let at_war = vec!["POL".to_string()];
    let u = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "POL"}),
        &Value::Null,
    );
    let mut st = State::default();
    note_not_executing(&mut st, "op", &u, true, &at_war, START);
    assert!(st.op_notes.is_empty(), "not before a day");
    note_not_executing(&mut st, "op", &u, true, &at_war, START + DAY + 1);
    assert!(st.op_notes["op:notexec:Army Group 1"].contains("NOT EXECUTING for 1.0 days"));
    note_not_executing(&mut st, "op", &u, false, &at_war, START + DAY + 2);
    assert!(st.op_notes.is_empty());
    assert!(!st.done.contains_key("op:op:notexec:Army Group 1"));
}

#[test]
fn at_war_a_stroke_the_game_draws_elsewhere_is_kept_and_executed_never_stacked() {
    // t1939n: four strokes at Gelderland came back over Antwerp, four arrows, none executing
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key("op:op_pol:exec"));
    // the group's arrow came off (the front reached its line); every new stroke goes elsewhere
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([{"kind": "front", "executing": true, "offensives": []}])
    });
    *game.diverge_to.borrow_mut() = Some(977);
    game.calls.borrow_mut().clear();
    for h in 0..12 {
        burst(&mut state, &game, &plan, START + 2 * DAY + h * 6);
    }
    let strokes = game
        .orders()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Army Group 1"))
        .count();
    assert_eq!(strokes, 1, "{:?}", game.orders());
    // the arrow it left executes
    let roster = game.roster.borrow().clone();
    let offs = offensives(&roster, "Army Group 1");
    assert_eq!(offs.len(), 1);
    assert_eq!(offs[0]["executing"], json!(true));
}

#[test]
fn orders_go_by_command_by_default_when_the_run_posts_both_battle_plan_families() {
    let none = json!({});
    let both = Some("set_game_speed,production, orders ,orders2,mio");
    assert!(orders_by_command(&none, both, Some("auto")));
    assert!(orders_by_command(&none, both, None));
    assert!(!orders_by_command(&none, both, Some("gui")));
    assert!(!orders_by_command(&none, Some("orders"), Some("auto")));
    assert!(!orders_by_command(&none, None, Some("auto")));
    assert!(!orders_by_command(
        &json!({"orders_by": "mouse"}),
        both,
        Some("auto")
    ));
    assert!(orders_by_command(
        &json!({"orders_by": "command"}),
        None,
        None
    ));
}

#[test]
fn the_opening_never_sends_an_echelon_back_into_the_army_the_width_thinned() {
    // t1939n: Army 3's six divisions went out for width and back in by the opening, six times
    let game = Game::new();
    game.unit("Nord", |r| {
        r["division_count"] = json!(14);
        r["division_limit"] = json!(24);
    });
    game.roster.borrow_mut()["armies"]
        .as_array_mut()
        .unwrap()
        .push(json!({"army": "Army 9", "army_group": null, "plan": [], "division_count": 6}));
    let f = json!({"enemy": "BEL", "own_states": [51]});
    let units = vec![unit(
        "Nord".into(),
        Role::Wing,
        &f,
        &json!({"target_line": [6]}),
    )];
    let wars = json!({"borders": [{"neighbour_tag": "BEL", "neighbour_states": [6],
        "hostile_divisions_in_border_states": 20}]});
    let op = json!({"id": "op", "opening": {"deadline_days": {"BEL": 16}, "ratio": 2}});
    let at_war = vec!["BEL".to_string()];
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    // the echelon came out of Nord itself
    state
        .layout
        .insert("echelon:op:Nord".into(), "Army 9".into());
    assert!(
        opening(&mut state, &game, "op", &op, &units, &roster, &wars, &at_war, "l", START)
            .unwrap()
            .is_none()
    );
    assert!(game.orders().is_empty(), "{:?}", game.orders());
    assert!(
        state.op_notes["op:opening:BEL"].contains("full for width"),
        "{:?}",
        state.op_notes
    );
    // an echelon of another army goes to it while it is not thinned
    let mut state = State::default();
    state
        .layout
        .insert("echelon:op:Mitte".into(), "Army 9".into());
    assert!(
        opening(&mut state, &game, "op", &op, &units, &roster, &wars, &at_war, "l", START)
            .unwrap()
            .is_some()
    );
    // but not once the width thinned it
    let mut state = State::default();
    state
        .layout
        .insert("echelon:op:Mitte".into(), "Army 9".into());
    state.done.insert("op:op:thinned:Nord".into(), START);
    game.calls.borrow_mut().clear();
    assert!(
        opening(&mut state, &game, "op", &op, &units, &roster, &wars, &at_war, "l", START)
            .unwrap()
            .is_none()
    );
    assert!(game.orders().is_empty());
}

#[test]
fn the_operations_execution_mode_is_sent_once_per_attacker_before_its_war() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["execution"] = json!("balanced");
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let modes: Vec<String> = game
        .orders()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_plan" && a["mode"] == json!("balanced"))
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert_eq!(modes.len(), 3, "{modes:?}");
    for a in ["Army Group 1", "Panzer", "Nord"] {
        assert!(modes.contains(&a.to_string()), "{modes:?}");
    }
    game.calls.borrow_mut().clear();
    burst(&mut state, &game, &plan, START + DAY);
    assert!(!game.orders().iter().any(|(_, a)| a["mode"].is_string()));
}

#[test]
fn a_second_echelon_without_a_general_gets_a_free_one_before_its_order() {
    // t1939n: "second echelon Army 1 holds its station 57: false no_commander"
    let game = Game::new();
    game.roster.borrow_mut()["armies"]
        .as_array_mut()
        .unwrap()
        .push(
            json!({"army": "Army 9", "army_group": null, "commander": null, "plan": [],
                     "exercising": false, "division_count": 6}),
        );
    *game.commanders.borrow_mut() = json!({"commanders": [
        {"name": "Busch", "id": "GER_busch", "assigned_to": "Mitte"},
        {"name": "Rundstedt", "id": "GER_r", "assigned_to": null, "rank": "field_marshal"},
        {"name": "Kluge", "id": "GER_k", "assigned_to": null}]});
    *game.supply.borrow_mut() = Some(supply_read(&[]));
    let plan = json!({"war": {"me": "GER"}});
    let op = json!({"id": "op", "stacking": {"by_width": false}});
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let wars = json!({"borders": []});
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    state.done.insert("op:op:exec".into(), START);
    state.done.insert("op:op:echmade:Army 9".into(), START);
    state
        .layout
        .insert("echelon:op:Mitte".into(), "Army 9".into());
    let line = stacking(
        &mut state, &game, &plan, "op", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("an order");
    assert!(
        line.contains("Kluge leads the second echelon Army 9"),
        "{line}"
    );
    assert_eq!(
        game.orders()[0],
        (
            "hoi4_army_commander".to_string(),
            json!({"army": "Army 9", "general": "Kluge"})
        )
    );
}

#[test]
fn an_advance_that_outruns_its_supply_waits_for_it_and_goes_on_when_it_is_back() {
    // t1939n (27 Nov 2026): 45 divisions in Dutch Brabant on local supply 1-2 of a demand of 8-9
    // pressed on and took nothing for ten days
    let game = Game::new();
    game.unit("Mitte", |r| {
        r["plan_executing"] = json!(true);
        r["motorization"] = json!(2);
    });
    let read = |pct: f64| {
        json!({"divisions": [
            {"id": "m1", "army": "Mitte", "province_id": 6496, "state_id": 35, "supply_percent": pct},
            {"id": "m2", "army": "Mitte", "province_id": 6496, "state_id": 35, "supply_percent": pct}]})
    };
    *game.supply.borrow_mut() = Some(read(20.0));
    let roster = game.roster.borrow().clone();
    let plan = json!({"war": {"relief_after_days": 2}});
    let op = json!({"id": "op_x", "supply": {"floor": 35}});
    let mut u = unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null);
    u.enemy = "HOL".into();
    let at_war = vec!["HOL".to_string()];
    let mut state = State::default();
    // below the plan's floor: the arrow stops, the front stays
    let got = supply_pace(
        &mut state, &game, &plan, "op_x", &op, &u, &roster, &at_war, "l", START,
    )
    .unwrap();
    assert!(
        matches!(&got, Paced::Acted(l) if l.contains("waits for its supply")),
        "{got:?}"
    );
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(false)));
    // while it waits: held (the relief spell starts), and after the relief delay a railway goes
    // toward the starving province from the nearest own node
    assert_eq!(
        supply_pace(
            &mut state,
            &game,
            &plan,
            "op_x",
            &op,
            &u,
            &roster,
            &at_war,
            "l",
            START + DAY / 2
        )
        .unwrap(),
        Paced::Held
    );
    let later = START + 3 * DAY;
    let got = supply_pace(
        &mut state, &game, &plan, "op_x", &op, &u, &roster, &at_war, "l", later,
    )
    .unwrap();
    assert!(
        matches!(&got, Paced::Acted(l) if l.contains("railway")),
        "{got:?}"
    );
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_railway_build"
        && a["to_province"] == json!(6496)
        && a["from_nearest_node"] == json!(true)));
    assert_eq!(
        supply_pace(&mut state, &game, &plan, "op_x", &op, &u, &roster, &at_war, "l", later)
            .unwrap(),
        Paced::Held
    );
    // the supply back at the resume level: it goes on (the REPAIR executes it again)
    *game.supply.borrow_mut() = Some(read(80.0));
    let back = later + DAY;
    assert_eq!(
        supply_pace(&mut state, &game, &plan, "op_x", &op, &u, &roster, &at_war, "l", back)
            .unwrap(),
        Paced::Go
    );
    assert!(!state.done.contains_key("op:op_x:supplyheld:Mitte"));
    // `supply.pace: false` keeps the rule off
    *game.supply.borrow_mut() = Some(read(10.0));
    let off = json!({"id": "op_x", "supply": {"floor": 35, "pace": false}});
    assert_eq!(
        supply_pace(
            &mut State::default(),
            &game,
            &plan,
            "op_x",
            &off,
            &u,
            &roster,
            &at_war,
            "l",
            back
        )
        .unwrap(),
        Paced::Go
    );
}

/// A plain read-only theatre for the start and hand-over rules: hoi4_wars and hoi4_armies as given.
struct Reads {
    wars: Value,
    armies: Value,
}
impl Tools for Reads {
    fn call(&self, name: &str, _args: &Value) -> Result<Value> {
        Ok(match name {
            "hoi4_wars" => self.wars.clone(),
            "hoi4_armies" => self.armies.clone(),
            _ => json!({}),
        })
    }
}

fn west() -> (Value, Reads) {
    let plan = json!({"operations": [
        {"id": "op_low", "enemies": ["HOL", "BEL"], "prepare_from": "", "group": "ag",
         "on_capitulation": {"next": "op_fra"},
         "formations": [{"army": "Mitte", "role": "line"},
                        {"army": "PzN", "role": "mobile", "front": {"enemy": "HOL", "own_states": [56]}},
                        {"army": "Wing", "role": "wing", "front": {"enemy": "BEL", "own_states": [51]}}]},
        {"id": "op_fra", "enemies": ["FRA"], "prepare_from": "capitulated:BEL",
         "execute_on": {"all": ["at_war_with:FRA", "capitulated:BEL"]},
         "formations": [{"army": "Mitte", "role": "line"},
                        {"army": "PzN", "role": "mobile", "front": {"enemy": "FRA", "own_states": [42]}}]}]});
    let reads = Reads {
        wars: json!({"wars": {"enemies": ["HOL", "BEL", "FRA"]},
            "borders": [{"neighbour_tag": "FRA", "neighbour_states": [28], "own_border_states": [42, 978]},
                        {"neighbour_tag": "BEL", "neighbour_states": [980], "own_border_states": [51]}]}),
        armies: json!({"armies": [
            {"army": "Mitte", "army_group": "AG", "division_count": 30, "plan": []},
            {"army": "PzN", "army_group": null, "division_count": 8, "plan": []},
            {"army": "Wing", "army_group": null, "division_count": 12, "plan": []}],
            "army_groups": [{"army_group": "AG", "plan": []}]}),
    };
    (plan, reads)
}

#[test]
fn france_at_war_starts_with_the_force_holland_frees_not_on_belgiums_capitulation() {
    // t1939n (27 Nov 2026): op_france waited on capitulated:BEL while the Belgian war stalled;
    // France had been at war since 1939 and its border stood open at 42 and 978
    let (plan, reads) = west();
    let ops = list(&plan, "operations").to_vec();
    let mut state = State::default();
    state.done.insert("op:op_low:prep".into(), START);
    // every army of op_fra is held by op_low: nothing to start with
    assert_eq!(free_start(&state, &reads, &ops, &ops[1], "op_fra"), None);
    // Holland is out: the armour that fought it goes on to op_fra (the group's enemy is out, so
    // the main weight no longer holds it); the Belgian wing and the line army stay
    let roster = reads.armies.clone();
    let (mut units, _) = units(&state, "op_low", &ops[0], &roster);
    for u in units.iter_mut() {
        if u.role == Role::Group || u.name == "PzN" || u.name == "Mitte" {
            u.enemy = "HOL".into();
        }
    }
    let at_war = vec!["BEL".to_string(), "FRA".to_string()];
    release_to_next(
        &mut state,
        &plan,
        "op_low",
        &ops[0],
        &mut units,
        &roster,
        &reads.wars,
        &["HOL".to_string()],
        &at_war,
        START + DAY,
    );
    assert!(released(&state, "op_low", "PzN"));
    assert!(!released(&state, "op_low", "Wing"));
    assert!(!released(&state, "op_low", "Mitte"));
    assert!(units.iter().all(|u| u.name != "PzN"));
    // op_low no longer owns it; op_fra starts with it, on its open border, and says its plan
    // trigger had not held
    assert!(!owned_names(&state, &plan, &ops[0], &roster).contains(&"PzN".to_string()));
    let why = free_start(&state, &reads, &ops, &ops[1], "op_fra").unwrap();
    assert!(
        why.contains("PzN") && why.contains("[42, 978]") && why.contains("had not held"),
        "{why}"
    );
    assert!(why.contains("Mitte (op_low)"), "{why}");
    // a plan that keeps the operation to its trigger
    let mut keep = ops[1].clone();
    keep["start"] = json!("trigger");
    assert_eq!(free_start(&state, &reads, &ops, &keep, "op_fra"), None);
}

// THE WEST (engineer 95): deep lines, executing orders stay, refinements rest

#[test]
fn by_command_a_plain_offensive_aims_at_the_far_edge_of_its_line_not_a_province_into_it() {
    // w92c (28 Nov 2026): every plain offensive was a stroke between two state centres that read
    // back 1-4 provinces in the first enemy state; 21-31 divisions piled on one province
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["orders_by"] = json!("command");
    let mut rows = vec![
        graph_row(660, 66, "plains", &[(670, 0.0), (850, 0.0)]),
        graph_row(670, 67, "plains", &[(660, 0.0), (860, 0.0)]),
        graph_row(850, 85, "plains", &[(660, 0.0), (851, 0.0), (860, 0.0)]),
        graph_row(851, 85, "forest", &[(850, 0.0), (861, 0.0), (500, 0.0)]),
        graph_row(860, 86, "plains", &[(670, 0.0), (850, 0.0), (861, 0.0)]),
        graph_row(861, 86, "plains", &[(860, 0.0), (851, 0.0), (100, 0.0)]),
        graph_row(100, 10, "plains", &[(861, 0.0), (101, 0.0)]),
        graph_row(101, 10, "plains", &[(100, 0.0), (880, 0.0)]),
        graph_row(880, 88, "plains", &[(101, 0.0), (881, 0.0), (600, 0.0)]),
        graph_row(881, 88, "plains", &[(880, 0.0)]),
    ];
    rows[9]["coastal"] = json!(true);
    *game.graph.borrow_mut() = Some(json!({"provinces": rows}));
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let off = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Army Group 1"))
        .expect("the group's offensive");
    let far = ints(&off.1["target_provinces"]);
    // the far border and the coast, every state of the line kept, nothing on our border
    for p in [880, 881] {
        assert!(far.contains(&p), "{far:?}");
    }
    for p in [850, 860] {
        assert!(!far.contains(&p), "{far:?}");
    }
    assert!(
        far.contains(&101) && far.contains(&851) && far.contains(&861),
        "{far:?}"
    );
    // the stroke's states go with it (the mouse fallback and the read-back cover)
    assert!(off.1["states"].is_array() || off.1["state_id"].is_i64());
    // without a graph read the stroke is drawn as before
    let game = Game::new();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let off = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_offensive" && a["army"] == json!("Army Group 1"))
        .expect("the group's offensive");
    assert!(off.1.get("target_provinces").is_none(), "{off:?}");
    // `deep_line: false` keeps the stroke
    let game = Game::new();
    *game.graph.borrow_mut() = Some(json!({"provinces": []}));
    let mut off_plan = plan.clone();
    off_plan["operations"][0]["deep_line"] = json!(false);
    let mut state = State::default();
    burst(&mut state, &game, &off_plan, START);
    assert!(!game
        .orders()
        .iter()
        .any(|(_, a)| a.get("target_provinces").is_some()));
}

#[test]
fn a_planning_gate_that_passed_leaves_no_note_behind() {
    // w92c: "planning 0.15 against 0.27" stood from W-142 to the end of the war
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    state.op_notes.insert(
        "op_pol:planning".into(),
        "planning 0.15 against 0.27".into(),
    );
    burst(&mut state, &game, &plan, START);
    assert!(!state.op_notes.contains_key("op_pol:planning"));
}

#[test]
fn a_refinement_rests_per_army_for_its_days() {
    let mut state = State::default();
    let op = json!({});
    assert!(refine_due(&state, "o", &op, "Mitte", START));
    refined(&mut state, "o", "Mitte", START);
    assert!(!refine_due(&state, "o", &op, "Mitte", START + 4 * DAY));
    assert!(refine_due(&state, "o", &op, "Sued", START + DAY));
    assert!(refine_due(
        &state,
        "o",
        &op,
        "Mitte",
        START + REFINE_DAYS * DAY
    ));
    let quick = json!({"refine_days": 0});
    assert!(refine_due(&state, "o", &quick, "Mitte", START));
}

#[test]
fn at_war_an_overstacked_line_is_not_thinned_by_default() {
    // w92c: 13 detach and merge orders in 28 days, each division arriving with planning 0
    let game = Game::new();
    let a = ids("a", 20);
    game.unit("Mitte", |r| {
        r["plan"] = json!([]);
        r["division_count"] = json!(20);
        r["states"] = json!({"980": 20});
    });
    let divs: Vec<(&str, &str, f64)> = a.iter().map(|d| (d.as_str(), "Mitte", 50.0)).collect();
    *game.supply.borrow_mut() = Some(supply_read(&[(9444, 980, 4.0, 20.0, divs)]));
    let op = json!({"id": "op_low", "enemies": ["BEL"]});
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let wars = json!({"wars": {"enemies": ["BEL"]},
        "borders": [{"neighbour_tag": "BEL", "neighbour_states": [6],
                     "own_border_states": [980, 51, 36], "uncovered_own_border_states": [51]}]});
    let plan = json!({"war": {"me": "GER"}});
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - DAY);
    let roster = game.roster.borrow().clone();
    for t in [START, START + DAY / 2, START + DAY] {
        assert!(
            stacking(&mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", t)
                .unwrap()
                .is_none()
        );
    }
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_detach"));
    assert!(state.op_notes["op_low:stacking"].contains("no thinning at war"));
}

#[test]
fn by_default_a_wing_attacks_with_the_joint_attack_and_never_alone() {
    let game = Game::new();
    *game.graph.borrow_mut() = Some(lux_graph());
    game.unit("Nord", |r| r["division_count"] = json!(7));
    game.unit("Mitte", |r| r["plan_executing"] = json!(false));
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_low", "war": "w", "enemies": ["BEL"]},
        {"id": "op_lux", "war": "w", "enemies": ["LUX"]}]});
    let op = plan["operations"][1].clone();
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "LUX".into();
    u.line = vec![8];
    // fifteen French divisions seen at the border: the count is no reason to wait
    let wars = json!({"wars": {"enemies": ["LUX", "FRA"]}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42],
         "neighbour_divisions_in_border_states": 1, "hostile_divisions_in_border_states": 15}]});
    let mut state = State::default();
    state.op_owned.insert("Mitte".into(), "op_low".into());
    let roster = game.roster.borrow().clone();
    // no attack of the war executes: never alone
    assert!(assert_guard(
        &mut state, &game, &plan, &op, &u, &roster, &wars, START
    ));
    // the group's attack executes: the wing goes with it at once
    game.unit("Mitte", |r| r["plan_executing"] = json!(true));
    let roster = game.roster.borrow().clone();
    assert!(!assert_guard(
        &mut state,
        &game,
        &plan,
        &op,
        &u,
        &roster,
        &wars,
        START + DAY
    ));
}

#[test]
fn in_the_declaration_s_burst_a_wing_executes_with_the_war_s_other_attackers() {
    // p101a (28 Nov 2026): Armee Nord (23) held 'never alone' through the burst that executed
    // the group and both Panzergruppen, and waited 70 game hours for the next war turn
    let game = Game::new();
    *game.graph.borrow_mut() = Some(lux_graph());
    game.unit("Nord", |r| r["division_count"] = json!(7));
    game.unit("Mitte", |r| r["plan_executing"] = json!(false));
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_low", "war": "w", "enemies": ["BEL"]},
        {"id": "op_lux", "war": "w", "enemies": ["LUX"]}]});
    let op = plan["operations"][1].clone();
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "LUX".into();
    u.line = vec![8];
    let wars = json!({"wars": {"enemies": []}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42],
         "neighbour_divisions_in_border_states": 1, "hostile_divisions_in_border_states": 15}]});
    let roster = game.roster.borrow().clone();
    // outside the burst nothing of the war executes yet: the wing holds
    let mut state = State::default();
    state.op_owned.insert("Mitte".into(), "op_low".into());
    assert!(assert_guard(
        &mut state, &game, &plan, &op, &u, &roster, &wars, START
    ));
    // in the burst (preexec this hour) the war's attackers execute with it: the wing goes too
    let mut state = State::default();
    state.op_owned.insert("Mitte".into(), "op_low".into());
    state.done.insert("preexec".into(), START);
    assert!(!assert_guard(
        &mut state, &game, &plan, &op, &u, &roster, &wars, START
    ));
    // alone in its war (no other attacker owned by an operation of it): it still holds
    let mut state = State::default();
    state.done.insert("preexec".into(), START);
    assert!(assert_guard(
        &mut state, &game, &plan, &op, &u, &roster, &wars, START
    ));
}

// THE ORDER STRUCTURE (engineer 95, after ctl92a): one root per enemy border, divisions spread

#[test]
fn by_command_a_group_front_takes_every_border_it_names_in_one_call() {
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["orders_by"] = json!("command");
    plan["operations"][0]["front"]["enemies"] = json!(["POL", "LIT"]);
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let front = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Army Group 1"))
        .expect("the group's front");
    assert_eq!(front.1["against"], json!(["POL", "LIT"]));
    assert_eq!(front.1["own_states"], json!([66, 67]));
}

fn two_fronts(game: &Game, holland: i64, belgium: i64) {
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([
            {"kind": "front", "id": 109, "executing": false, "divisions": holland,
             "line": {"states": [57, 56]}, "offensives": []},
            {"kind": "front", "id": 110, "executing": false, "divisions": belgium,
             "line": {"states": [42]}, "offensives": []}]);
    });
}

#[test]
fn a_group_with_two_fronts_spreads_its_divisions_and_each_border_gets_its_own_deep_attack() {
    // ctl92a (28 Nov 2026): Holland's front 0 divisions, Belgium's 68
    let game = Game::new();
    two_fronts(&game, 0, 68);
    let wars = json!({"wars": {"enemies": []}, "borders": [
        {"neighbour_tag": "HOL", "neighbour_states": [7], "own_border_states": [57, 56]},
        {"neighbour_tag": "BEL", "neighbour_states": [6], "own_border_states": [42]}]});
    let mut grp = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "HOL", "enemies": ["HOL", "BEL"], "own_states": [57, 56, 42]}),
        &json!({"target_line": [7]}),
    );
    grp.members = vec!["Mitte".into()];
    assert_eq!(grp.enemies, vec!["BEL".to_string()]);
    let units = vec![grp];
    let mut state = State::default();
    state.done.insert(key("op", "by_command"), 1);
    state.done.insert(key("op", "deep_line"), 1);
    let roster = game.roster.borrow().clone();
    let line = border_fronts(
        &mut state,
        &game,
        "op",
        &json!({}),
        &units,
        &roster,
        &wars,
        "l",
        START,
    )
    .unwrap()
    .expect("a spread");
    assert!(
        line.contains("spread over its 2 fronts") && line.contains("stands empty"),
        "{line}"
    );
    assert!(game.orders().iter().any(|(n, a)| n == "hoi4_army_plan"
        && a["army"] == json!("Army Group 1")
        && a["distribute"] == json!(true)));
    // the Belgian root is a border front, the Dutch one the group's own line
    assert!(border_front(
        &state,
        "op",
        "Army Group 1",
        &json!({"id": 110})
    ));
    assert!(!border_front(
        &state,
        "op",
        "Army Group 1",
        &json!({"id": 109})
    ));
    // spread: no second spread the same day, and none while both fronts hold divisions
    two_fronts(&game, 30, 38);
    game.calls.borrow_mut().clear();
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(420, 42, "plains", &[(60, 0.0)]),
        graph_row(60, 6, "forest", &[(420, 0.0), (61, 0.0)]),
        graph_row(61, 6, "plains", &[(60, 0.0), (900, 0.0)])]}));
    let roster = game.roster.borrow().clone();
    // c11w (6 Dec 2026): no offensive against BEL before the war with it (the module refused it
    // six times from 04.10 and the order was given up on the first war day)
    let none = border_fronts(
        &mut state,
        &game,
        "op",
        &json!({}),
        &units,
        &roster,
        &wars,
        "l",
        START + DAY,
    )
    .unwrap();
    assert!(none.is_none(), "{none:?}");
    assert!(!game
        .orders()
        .iter()
        .any(|(n, _)| n == "hoi4_army_offensive"));
    assert!(state.op_notes["op:bfront:Army Group 1:110"]
        .contains("no offensive before the war with BEL"));
    let wars = json!({"wars": {"enemies": ["HOL", "BEL"]}, "borders": [
        {"neighbour_tag": "HOL", "neighbour_states": [7], "own_border_states": [57, 56]},
        {"neighbour_tag": "BEL", "neighbour_states": [6], "own_border_states": [42]}]});
    let line = border_fronts(
        &mut state,
        &game,
        "op",
        &json!({}),
        &units,
        &roster,
        &wars,
        "l",
        START + DAY,
    )
    .unwrap()
    .expect("the Belgian front's attack");
    assert!(line.contains("against BEL from its front 110"), "{line}");
    let off = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_offensive")
        .unwrap();
    assert_eq!(off.1["parent_order"], json!(110));
    assert_eq!(ints(&off.1["target_provinces"]), vec![61]);
    assert!(!game
        .orders()
        .iter()
        .any(|(_, a)| a["distribute"].is_boolean()));
    // a border offensive the game did not take rests its front longer after each failure in a
    // row (w129a: one posted and never executed, ten times, once a game day)
    {
        let mut st = State::default();
        st.done.insert(key("op", "by_command"), 1);
        st.done.insert(key("op", "deep_line"), 1);
        // the group's two fronts were spread already (above): this block starts at the attack
        st.done.insert(key("op", "spread:Army Group 1:2"), START);
        *game.refuse_all.borrow_mut() = true;
        // at war with Belgium (its front's enemy) only
        let bel = json!({"wars": {"enemies": ["BEL"]}, "borders": wars["borders"].clone()});
        let tries = |st: &mut State, at: GameHour| -> usize {
            st.clock = at;
            // border fronts run inside the operation (`one` sets it), on the war's scale
            st.op_acting = true;
            game.calls.borrow_mut().clear();
            let _ = border_fronts(st, &game, "op", &json!({}), &units, &roster, &bel, "l", at);
            game.orders()
                .iter()
                .filter(|(n, _)| n == "hoi4_army_offensive")
                .count()
        };
        let t0 = START + 3 * DAY;
        assert_eq!(tries(&mut st, t0), 1);
        assert_eq!(tries(&mut st, t0 + DAY + 1), 0, "a failure rests 2 days");
        assert_eq!(tries(&mut st, t0 + 2 * DAY + 1), 1);
        assert_eq!(
            tries(&mut st, t0 + 5 * DAY + 1),
            0,
            "the second rests 4 days"
        );
        *game.refuse_all.borrow_mut() = false;
        // F77 (live zra: an offensive refused army_has_no_front 18 times): a third identical
        // send waits for a changed fact (the held try rests the front again); once one has
        // come, it goes after that rest
        assert_eq!(
            tries(&mut st, t0 + 6 * DAY + 2),
            0,
            "no third unchanged send"
        );
        st.inputs_changed();
        let again = (7..=20).find(|d| tries(&mut st, t0 + d * DAY + 3) == 1);
        assert!(again.is_some(), "sent again once a fact changed");
        assert!(!st.done.contains_key(&key("op", "opbfail:Army Group 1:110")));
    }
    // the group's own line offensive never counts the border front's arrow
    game.unit("Army Group 1", |r| {
        r["plan"][1]["offensives"] = json!([{"id": 111, "target": {"states": [6]}}]);
    });
    let roster = game.roster.borrow().clone();
    assert!(!line_offensives(&state, "op", &roster, "Army Group 1")
        .iter()
        .any(|o| o["id"] == json!(111)));
    assert!(offensives(&roster, "Army Group 1")
        .iter()
        .any(|o| o["id"] == json!(111)));
}

/// A battle as hoi4_battles {divisions} lists it: province, our side, our and the enemy side's
/// hours until broken, our engaged division ids, the enemy's tags.
fn battle_row(p: i64, us: f64, them: f64, ids: &[&str], tags: &[&str]) -> Value {
    json!({"province": p, "our_side": "attacker",
           "attacker": {"hours_until_broken": us, "reserve_divisions": [],
                        "engaged_divisions": ids.iter().map(|i| json!({"id": i})).collect::<Vec<_>>()},
           "defender": {"hours_until_broken": them, "tags": tags}})
}

/// hoi4_war_stats with the player's losses and the enemy's in one relation per enemy.
fn war_stats(rows: &[(&str, f64, f64)]) -> Value {
    let relations: Vec<Value> = rows
        .iter()
        .map(|(t, own, enemy)| {
            json!({"countries": [{"tag": "GER", "casualties": own}, {"tag": t, "casualties": enemy}]})
        })
        .collect();
    json!({"player": {"tag": "GER"}, "wars": [{"includes_player": true, "relations": relations}]})
}

#[test]
fn at_war_the_mode_follows_the_battles_and_the_losses_of_the_attack() {
    // o96a (28 Nov 2026, the Low Countries by hand): balanced from W to W+21 took 7 of 91 Dutch
    // points at 0.92 enemy losses to 1 own over W+10..W+18; rush took Holland in 6 days
    let game = Game::new();
    game.unit("Nord", |r| r["plan_executing"] = json!(true));
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "n1", "army": "Nord"}, {"id": "n2", "army": "Nord"}, {"id": "x1", "army": "Other"}]}));
    // W+1: the Ardennes 3488 and 11562 are won (the defender breaks first), Luxembourg 6583 lost
    *game.battles.borrow_mut() = Some(json!({"list": [
        battle_row(3488, 786.0, 139.0, &["n1"], &["BEL"]),
        battle_row(11562, 2120.0, 90.0, &["n2"], &["BEL", "HOL"]),
        battle_row(6583, 549.0, 1113.0, &["n2"], &["FRA", "LUX"]),
        battle_row(1, 10.0, 900.0, &["x1"], &["POL"])]}));
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "BEL".into();
    let units = vec![u];
    let at_war = vec!["BEL".to_string(), "HOL".to_string(), "LUX".to_string()];
    let op = json!({"id": "op_low", "enemies": ["BEL", "HOL", "LUX"]});
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let run = |state: &mut State, op: &Value, t: GameHour| {
        war_modes(state, &game, "op_low", op, &units, &roster, &at_war, "l", t).unwrap()
    };
    // too few losses to judge, 2 of 3 battles won: the attack presses at once
    assert!(run(&mut state, &op, START).is_some());
    let modes = |game: &Game| -> Vec<String> {
        game.orders()
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && text(&a["army"]) == "Nord")
            .map(|(_, a)| text(&a["mode"]).to_string())
            .collect()
    };
    assert_eq!(modes(&game), vec!["rush"]);
    assert!(state.op_notes["op_low:mode:Nord"].contains("2 of 3 battles won"));
    // read again only after its two days; the same mode is never sent twice
    assert!(run(&mut state, &op, START + DAY).is_none());
    // W+10.5: the war's losses 22699 enemy to 6198 own, most battles lost: rush stays
    *game.war_stats.borrow_mut() = Some(war_stats(&[
        ("HOL", 1152.0, 10719.0),
        ("BEL", 3078.0, 11754.0),
        ("LUX", 1968.0, 226.0),
    ]));
    *game.battles.borrow_mut() = Some(json!({"list": [
        battle_row(13375, 508.0, 526.0, &["n1"], &["BEL", "FRA"]),
        battle_row(391, 234.0, 1248.0, &["n2"], &["BEL", "HOL"])]}));
    assert!(run(&mut state, &op, START + 2 * DAY).is_none());
    assert_eq!(modes(&game), vec!["rush"]);
    assert!(state.op_notes["op_low:mode:Nord"].contains("losses 3.66 enemy to 1 own"));
    assert!(winning(&state, "op_low", &op, "Nord", START + 2 * DAY));
    // W+18.5: 13428 more own losses against 12347: our losses outrun theirs, balanced
    *game.war_stats.borrow_mut() = Some(war_stats(&[
        ("HOL", 3793.0, 15974.0),
        ("BEL", 11692.0, 18846.0),
        ("LUX", 4141.0, 226.0),
    ]));
    assert!(run(&mut state, &op, START + 4 * DAY).is_some());
    assert_eq!(modes(&game), vec!["rush", "balanced"]);
    assert!(state.op_notes["op_low:mode:Nord"].contains("over the last days"));
    assert!(!winning(&state, "op_low", &op, "Nord", START + 4 * DAY));
    // a plan that names its mode keeps it; no battle read, nothing judged
    let fixed = json!({"id": "op_low", "execution": "rush"});
    assert!(run(&mut state, &fixed, START + 10 * DAY).is_none());
    *game.battles.borrow_mut() = None;
    assert!(run(&mut state, &op, START + 10 * DAY).is_none());
    assert_eq!(modes(&game).len(), 2);
}

#[test]
fn w10f_no_rush_while_the_decisive_objective_leaves_forts_alone() {
    // w10f (5 Dec 2026): Army Group 3 went rush on 1940.06.29 with a front on the Maginot
    let game = Game::new();
    game.unit("Nord", |r| r["plan_executing"] = json!(true));
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "n1", "army": "Nord"}, {"id": "n2", "army": "Nord"}]}));
    *game.battles.borrow_mut() = Some(json!({"list": [
        battle_row(3488, 786.0, 139.0, &["n1"], &["FRA"]),
        battle_row(11562, 2120.0, 90.0, &["n2"], &["FRA"]),
        battle_row(6583, 549.0, 1113.0, &["n2"], &["FRA"])]}));
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "FRA".into();
    let units = vec![u];
    let at_war = vec!["FRA".to_string()];
    let op = json!({"id": "op_fra", "enemies": ["FRA"]});
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    state.done.insert(key("op_fra", "decisiveoff:28"), START);
    assert!(
        war_modes(&mut state, &game, "op_fra", &op, &units, &roster, &at_war, "l", START)
            .unwrap()
            .is_some()
    );
    let sent: Vec<String> = game
        .orders()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_plan")
        .map(|(_, a)| text(&a["mode"]).to_string())
        .collect();
    assert_eq!(sent, vec!["balanced"]);
    assert!(state.op_notes["op_fra:mode:Nord"].contains("leaves forts alone"));
}

#[test]
fn a_starving_attack_that_wins_on_its_losses_is_not_stopped_for_its_supply() {
    let game = Game::new();
    game.unit("Nord", |r| r["plan_executing"] = json!(true));
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "n1", "army": "Nord", "supply_percent": 20.0},
        {"id": "n2", "army": "Nord", "supply_percent": 24.0}]}));
    let mut u = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    u.enemy = "BEL".into();
    let at_war = vec!["BEL".to_string()];
    let op = json!({"id": "op_low", "enemies": ["BEL"], "supply": {"floor": 35}});
    let plan = json!({"war": {"me": "GER"}});
    let roster = game.roster.borrow().clone();
    let stops = |game: &Game| {
        game.orders()
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(false))
            .count()
    };
    // the mode rule read a winning attack: it goes on, its supply note says why
    let mut state = State::default();
    state.done.insert(key("op_low", "modewin:Nord"), START);
    let paced = supply_pace(
        &mut state, &game, &plan, "op_low", &op, &u, &roster, &at_war, "l", START,
    )
    .unwrap();
    assert_ne!(paced, Paced::Held);
    assert_eq!(stops(&game), 0);
    assert!(state.op_notes["op_low:supply:Nord"].contains("the attack wins on its losses"));
    // no such reading (or a stale one): the advance waits for its supply as before
    let mut state = State::default();
    state
        .done
        .insert(key("op_low", "modewin:Nord"), START - 30 * DAY);
    let paced = supply_pace(
        &mut state, &game, &plan, "op_low", &op, &u, &roster, &at_war, "l", START,
    )
    .unwrap();
    assert!(matches!(paced, Paced::Acted(_)), "{paced:?}");
    assert_eq!(stops(&game), 1);
}

// CAPACITY (engineer 99, after o96a): fronts weighted by what their stretch can fight with and
// feed; the reserve of a full battle moves sideways to a front with room

fn capacity_theatre(game: &Game, holland: i64, belgium: i64) {
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([
            {"kind": "front", "id": 109, "executing": true, "divisions": holland,
             "line": {"states": [57], "ids": [571, 572]}, "offensives": []},
            {"kind": "front", "id": 110, "executing": true, "divisions": belgium,
             "line": {"states": [42], "ids": [421]}, "offensives": []}]);
    });
    // the Dutch plains (71 from two own provinces, 72 from one), the Ardennes forest (61)
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(571, 57, "plains", &[(71, 0.0), (572, 0.0)]),
        graph_row(572, 57, "plains", &[(71, 0.0), (72, 0.0), (571, 0.0)]),
        graph_row(421, 42, "plains", &[(61, 0.0)]),
        graph_row(71, 7, "plains", &[(571, 0.0), (572, 0.0)]),
        graph_row(72, 7, "plains", &[(572, 0.0)]),
        graph_row(61, 6, "forest", &[(421, 0.0)])]}));
    // o96a W+10: 26 divisions in the forest province on 1.66 supply against 21.3
    let mut divisions: Vec<Value> = (0..26)
        .map(|i| json!({"id": format!("m{i}"), "army": "Mitte", "province_id": 421}))
        .collect();
    divisions
        .extend((0..4).map(|i| json!({"id": format!("s{i}"), "army": "Sued", "province_id": 571})));
    *game.supply.borrow_mut() = Some(json!({"divisions": divisions, "provinces": [
        {"province_id": 421, "divisions": 26, "supply": 1.66, "demand": 21.3},
        {"province_id": 571, "divisions": 4, "supply": 4.6, "demand": 3.3}]}));
}

#[test]
fn fronts_are_weighted_by_what_their_stretch_fights_with_and_feeds_and_a_full_battle_s_reserve_goes_sideways(
) {
    let game = Game::new();
    capacity_theatre(&game, 0, 68);
    let wars = json!({"wars": {"enemies": []}, "borders": [
        {"neighbour_tag": "HOL", "neighbour_states": [7], "own_border_states": [57]},
        {"neighbour_tag": "BEL", "neighbour_states": [6], "own_border_states": [42]}]});
    let mut grp = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "HOL", "enemies": ["HOL", "BEL"], "own_states": [57, 42]}),
        &json!({"target_line": [7]}),
    );
    grp.members = vec!["Mitte".into(), "Sued".into()];
    let units = vec![grp];
    let op = json!({"id": "op", "enemies": ["HOL", "BEL"], "refine_days": 0});
    let mut state = State::default();
    state.done.insert(key("op", "by_command"), 1);
    state.done.insert(key("op", "deep_line"), 1);
    let run = |state: &mut State, t: GameHour| {
        let roster = game.roster.borrow().clone();
        border_fronts(state, &game, "op", &op, &units, &roster, &wars, "l", t).unwrap()
    };
    // 1. the spread: the Dutch plains take 10 (6 from two sides into 71, 4 into 72), the forest
    // from one side 3 (and 4 fed at half supply): weights, not lengths
    let line = run(&mut state, START).expect("a spread");
    assert!(line.contains("by capacity"), "{line}");
    let spread = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_plan" && a["distribute"].is_object())
        .expect("a spread by weights");
    assert_eq!(
        spread.1["distribute"]["weights"],
        json!({"109": 10, "110": 3})
    );
    // 2. in the prepare a spread far from the rooms is spread again by them
    capacity_theatre(&game, 1, 44);
    game.calls.borrow_mut().clear();
    let line = run(&mut state, START + DAY).expect("a spread again");
    assert!(line.contains("spread again by capacity"), "{line}");
    // 3. at war: the forest battle holds 9 in reserve behind 3 engaged; the Dutch front has room
    state.done.insert(key("op", "exec"), START);
    capacity_theatre(&game, 5, 40);
    let reserve: Vec<Value> = (0..9)
        .map(|i| json!({"id": format!("m{i}"), "org": 40.0 + i as f64, "province": 421}))
        .collect();
    *game.battles.borrow_mut() = Some(json!({"list": [
        {"province": 61, "our_side": "attacker", "width": {"directions": 1},
         "attacker": {"engaged": 3, "reserve": 9, "reserve_divisions": reserve}}]}));
    game.calls.borrow_mut().clear();
    let line = run(&mut state, START + 2 * DAY).expect("a move sideways");
    assert!(line.contains("sideways onto front 109"), "{line}");
    let assign = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_plan" && a["assign"].is_object())
        .expect("an assign");
    assert_eq!(assign.1["assign"]["order"], json!(109));
    // the Dutch front has room for 5 of the 6 beyond the engaged: the freshest go
    assert_eq!(
        strings(&assign.1["assign"], "divisions"),
        vec!["m8", "m7", "m6", "m5", "m4"]
    );
    assert!(state.op_notes["op:capacity:Army Group 1"].contains("breadth: 1 of 2"));
}

#[test]
fn the_armour_leaves_a_rough_ground_battle_s_reserve_and_goes_where_its_ground_is_cheapest() {
    // o96a (28 Nov 2026): the Panzer divisions waited in the reserve of the Ardennes forest
    // battle 3488 (state 980) while the Brabant plains battle had none
    let game = Game::new();
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "BEL"}),
        &Value::Null,
    );
    u.spear = true;
    u.line = vec![8];
    // Luxembourg, the plan's own thrust, is taken
    *game.held.borrow_mut() = vec![8];
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "p0", "army": "Panzer", "province_id": 420, "state_id": 42},
        {"id": "p1", "army": "Panzer", "province_id": 420, "state_id": 42},
        {"id": "p2", "army": "Panzer", "province_id": 420, "state_id": 42}]}));
    // from Moselland 420: straight into the Ardennes forest 3488, or round through own Rheinland
    // 510 into the plains of Wallonia 340
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(420, 42, "plains", &[(3488, 0.0), (510, 0.0)]),
        graph_row(510, 51, "plains", &[(420, 0.0), (340, 0.0)]),
        graph_row(3488, 980, "forest", &[(420, 0.0), (340, 0.0)]),
        graph_row(340, 34, "plains", &[(510, 0.0), (3488, 0.0)])]}));
    let wars = json!({"wars": {"enemies": ["BEL"]}, "borders": [
        {"neighbour_tag": "BEL", "neighbour_states": [980, 34], "own_border_states": [42, 51]}]});
    let op = json!({"id": "op", "enemies": ["BEL"]});
    let plan = json!({"war": {"me": "GER"}});
    let at_war = vec!["BEL".to_string()];
    let op_line = [980, 34];
    let mut state = State::default();
    // 1. the next objective by the armour's cost: round the forest
    armour_ground(
        &mut state, &game, &plan, "op", &op, &u, &op_line, &wars, &at_war, START,
    );
    assert_eq!(state.done.get(&key("op", "armourpick:Panzer")), Some(&34));
    let roster = game.roster.borrow().clone();
    let next = spear_line(&mut state, "op", &roster, &u, "GER", &game, &op_line, START);
    assert_eq!(next, vec![34]);
    // 2. the spearhead was given the forest state and its divisions wait in a forest battle's
    // reserve: the state goes to the infantry
    state.done.insert(key("op", "spearfor:Panzer"), 980);
    *game.battles.borrow_mut() = Some(json!({"list": [
        {"province": 3488, "our_side": "attacker",
         "lines": [{"line": "terrain", "value": -0.15}],
         "attacker": {"engaged_divisions": [{"id": "x1"}],
                      "reserve_divisions": [{"id": "p0"}, {"id": "p1"}, {"id": "p2"}]}}]}));
    armour_ground(
        &mut state,
        &game,
        &plan,
        "op",
        &op,
        &u,
        &op_line,
        &wars,
        &at_war,
        START + DAY,
    );
    assert!(state.done.contains_key(&key("op", "spearskip:Panzer:980")));
    assert!(state.op_notes["op:armour:Panzer"].contains("rough-ground battles (3488)"));
    // the plan's own thrust is never given up for its ground
    let mut own = u.clone();
    own.line = vec![980];
    *game.held.borrow_mut() = vec![];
    let mut state = State::default();
    state.done.insert(key("op", "spearfor:Panzer"), 980);
    armour_ground(
        &mut state, &game, &plan, "op", &op, &own, &op_line, &wars, &at_war, START,
    );
    assert!(!state.done.contains_key(&key("op", "spearskip:Panzer:980")));
    assert!(state.op_notes["op:armour:Panzer"].contains("plan's own thrust: kept"));
}

#[test]
fn the_armour_goes_for_the_state_worth_most_per_ground_cost_not_the_cheapest_corner() {
    // p101c (28 Nov 2026): from German Silesia the cheapest contact state was Trans-Olza (72,
    // worth 2); Guderian's 8 mobile divisions went there and fought no battle in 8 days while
    // Lodz (87, 10 victory points) lay three plains steps away
    let game = Game::new();
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "POL"}),
        &Value::Null,
    );
    u.spear = true;
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "p0", "army": "Panzer", "province_id": 710, "state_id": 71},
        {"id": "p1", "army": "Panzer", "province_id": 710, "state_id": 71}]}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(710, 71, "plains", &[(720, 0.0), (670, 0.0)]),
        graph_row(720, 72, "plains", &[(710, 0.0)]),
        graph_row(670, 67, "plains", &[(710, 0.0), (675, 0.0)]),
        graph_row(675, 67, "plains", &[(670, 0.0), (870, 0.0)]),
        graph_row(870, 87, "plains", &[(675, 0.0), (871, 0.0)]),
        graph_row(871, 87, "plains", &[(870, 0.0)])]}));
    *game.pol_rows.borrow_mut() = Some(json!([
        {"state_id": 72, "controller": "POL", "victory_points_total": 0},
        {"state_id": 87, "controller": "POL", "victory_points_total": 10}]));
    let wars = json!({"wars": {"enemies": ["POL"]}, "borders": [
        {"neighbour_tag": "POL", "neighbour_states": [72, 87], "own_border_states": [71, 67]}]});
    let op = json!({"id": "op", "enemies": ["POL"]});
    let plan = json!({"war": {"me": "GER"}});
    let at_war = vec!["POL".to_string()];
    let mut state = State::default();
    armour_ground(
        &mut state,
        &game,
        &plan,
        "op",
        &op,
        &u,
        &[],
        &wars,
        &at_war,
        START,
    );
    assert_eq!(state.done.get(&key("op", "armourpick:Panzer")), Some(&87));
    let note = &state.op_notes["op:armour:Panzer"];
    assert!(note.contains("state 87 (worth 102"), "{note}");
    // with no victory point anywhere the cheaper state still wins (worth = its provinces)
    *game.pol_rows.borrow_mut() = Some(json!([
        {"state_id": 72, "controller": "POL", "victory_points_total": 0},
        {"state_id": 87, "controller": "POL", "victory_points_total": 0}]));
    let mut state = State::default();
    armour_ground(
        &mut state,
        &game,
        &plan,
        "op",
        &op,
        &u,
        &[],
        &wars,
        &at_war,
        START,
    );
    assert_eq!(state.done.get(&key("op", "armourpick:Panzer")), Some(&72));
}

// SUPPLY BEFORE THE ATTACK (engineer 99, after o96a)

#[test]
fn before_the_attack_the_unrailed_node_feeding_the_most_starved_start_province_gets_a_railway() {
    let game = Game::new();
    // o96a W+10: 26 divisions in the Ardennes forest province 3488 on 1.66 against 21.3, fed by a
    // hub in 3500 with no railway; 8 in 11562 on 2.0 against 5.0, fed by the railed node 11500; 6
    // in Rheinland 3444 with headroom
    let ids = |prefix: &str, n: usize| -> Vec<Value> {
        (0..n).map(|i| json!(format!("{prefix}{i}"))).collect()
    };
    let mut divisions: Vec<Value> = Vec::new();
    for (prefix, n) in [("a", 26), ("b", 8), ("c", 6)] {
        for i in 0..n {
            divisions.push(json!({"id": format!("{prefix}{i}"), "army": "Mitte"}));
        }
    }
    *game.supply.borrow_mut() = Some(json!({"divisions": divisions,
        "supply_nodes": [{"node": 1, "kind": "hub", "province_id": 3500, "railway_level": 0},
                         {"node": 2, "kind": "hub", "province_id": 11500, "railway_level": 2}],
        "provinces": [
        {"province_id": 11562, "state_id": 35, "divisions": 8, "division_ids": ids("b", 8),
         "supply": 2.03, "demand": 4.98, "railway_level": 2,
         "flows": [{"node": 2, "flow": 2.0, "node_province": 11500}]},
        {"province_id": 3488, "state_id": 980, "divisions": 26, "division_ids": ids("a", 26),
         "supply": 1.66, "demand": 21.3, "railway_level": 0,
         "flows": [{"node": 2, "flow": 0.2, "node_province": 11500},
                   {"node": 1, "flow": 1.4, "node_province": 3500}]},
        {"province_id": 3444, "state_id": 51, "divisions": 6, "division_ids": ids("c", 6),
         "supply": 4.57, "demand": 1.75, "railway_level": 0}]}));
    let u = unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null);
    let units = vec![u];
    let op = json!({"id": "op"});
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let line = prepare_supply(&mut state, &game, "op", &op, &units, &roster, "l", START)
        .unwrap()
        .expect("a railway");
    assert!(
        line.contains("railway to the supply node in province 3500, which feeds province 3488"),
        "{line}"
    );
    let rail = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_railway_build")
        .unwrap();
    assert_eq!(rail.1["to_province"], json!(3500));
    assert_eq!(rail.1["from_nearest_node"], json!(true));
    assert!(rail.1.get("to_nearest_node").is_none());
    let note = &state.op_notes["op:supply_prepare"];
    assert!(note.contains("3488 (state 980): 26 divisions at 8% of their need, fed by node 3500 railway 0, node 11500 railway 2"), "{note}");
    assert!(note.contains("11562 (state 35): 8 divisions"));
    // once a day; the same node not again for 30 days; a province fed by railed nodes only never
    assert!(prepare_supply(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        "l",
        START + 1
    )
    .unwrap()
    .is_none());
    assert!(prepare_supply(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        "l",
        START + DAY
    )
    .unwrap()
    .is_none());
    // switched off by the plan
    let off = json!({"id": "op", "supply": {"prepare": false}});
    let mut state = State::default();
    assert!(
        prepare_supply(&mut state, &game, "op", &off, &units, &roster, "l", START)
            .unwrap()
            .is_none()
    );
}

#[test]
fn with_no_feeding_node_read_the_worst_fed_start_province_gets_its_nearest_railway_end() {
    // w96d (28 Nov 2026): every start province 'fed by no node' and no railway in the prepare
    let game = Game::new();
    let divisions: Vec<Value> = (0..20)
        .map(|i| json!({"id": format!("a{i}"), "army": "Mitte"}))
        .collect();
    let ids: Vec<Value> = (0..20).map(|i| json!(format!("a{i}"))).collect();
    *game.supply.borrow_mut() = Some(json!({"divisions": divisions, "provinces": [
        {"province_id": 17, "state_id": 86, "divisions": 20, "division_ids": ids,
         "supply": 2.0, "demand": 20.0, "railway_level": 0, "flows": []}]}));
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let op = json!({"id": "op"});
    let line = prepare_supply(&mut state, &game, "op", &op, &units, &roster, "l", START)
        .unwrap()
        .expect("a railway");
    assert!(line.contains("railway toward province 17"), "{line}");
    let rail = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_railway_build")
        .unwrap();
    assert_eq!(
        rail.1,
        json!({"to_province": 17, "to_state": 86, "to_nearest_node": true, "from_nearest_node": true})
    );
    assert!(state.op_notes["op:supply_prepare"].contains("no node read (no flow in the read)"));
    // not again for the same province within 30 days
    assert!(prepare_supply(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        "l",
        START + DAY
    )
    .unwrap()
    .is_none());
}

// THE STUCK POINT (engineer 99, after o96a)

#[test]
fn a_battle_stuck_for_days_is_attacked_by_the_idle_divisions_on_its_unused_side() {
    let game = Game::new();
    *game.battles.borrow_mut() = Some(json!({"list": [
        {"province": 6583, "state": 8, "hours": 100, "our_side": "attacker", "winning": "defender",
         "width": {"attacker_max": 60.0, "attacker_engaged": 20.0, "full": false},
         "attacker": {"engaged_divisions": [{"id": "m1", "province": 6600, "width": 10.0},
                                            {"id": "m2", "province": 6600, "width": 10.0}]},
         "defender": {}}]}));
    let d = |id: &str, p: i64| json!({"id": id, "army": "Mitte", "template": "Inf", "province_id": p, "organisation": 60.0});
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        d("m1", 6600), d("m2", 6600), d("m3", 6601), d("m4", 6601), d("m5", 6601)]}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        {"province": 6583, "state_id": 8, "borders": [{"province": 6600}, {"province": 6601}]}]}));
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let roster = game.roster.borrow().clone();
    let op = json!({"id": "op"});
    let mut state = State::default();
    let line = stuck_push_step(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &Value::Null,
        "l",
        START,
    )
    .unwrap()
    .expect("a push");
    assert!(
        line.contains("stuck point: the battle at 6583 stood 4 days"),
        "{line}"
    );
    let mv = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_move")
        .unwrap();
    assert_eq!(mv.1["province_id"], json!(6583));
    // the move tool takes the state with the province (w96d: invalid_arguments without it)
    assert_eq!(mv.1["state_id"], json!(8));
    assert_eq!(mv.1["divisions"], json!(["m3", "m4", "m5"]));
    // once a day; the same battle not again within 5 days; off by the plan
    assert!(stuck_push_step(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &Value::Null,
        "l",
        START + 1
    )
    .unwrap()
    .is_none());
    assert!(stuck_push_step(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &Value::Null,
        "l",
        START + DAY
    )
    .unwrap()
    .is_none());
    let mut state = State::default();
    let off = json!({"id": "op", "push": false});
    assert!(stuck_push_step(
        &mut state,
        &game,
        "op",
        &off,
        &units,
        &roster,
        &Value::Null,
        "l",
        START
    )
    .unwrap()
    .is_none());
}

#[test]
fn the_opening_s_need_against_a_small_enemy_is_room_for_a_loan_whatever_the_width_reads() {
    // w101a W+5 (28 Nov 2026): op_lowlands' battles took 51 divisions and 75 stood there (room
    // -24), Luxembourg had 8 facing it against 13 French; Army 1 (24) and Army 10 (4) stood at home
    let roster = json!({"armies": [
        {"army": "Army 7", "division_count": 8, "states": {"42": 8}},
        {"army": "Armee West Süd", "division_count": 14, "states": {"42": 14}},
        {"army": "Army 2", "division_count": 10, "states": {"51": 10}},
        {"army": "Army 1", "division_count": 24, "states": {"68": 24}},
        {"army": "Army 10", "division_count": 4, "states": {"64": 4}}]});
    let wars = json!({"wars": {"at_war": true, "enemies": ["LUX", "BEL", "HOL", "FRA"]},
        "borders": [{"neighbour_tag": "LUX", "own_border_states": [42], "neighbour_states": [8]}]});
    let ops = json!([
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"], "stacking": {"by_width": true},
         "opening": {"deadline_days": {"LUX": 4}, "ratio": 2},
         "formations": [{"army": "Army 2", "role": "line"},
                        {"army": "Army 7", "role": "mobile"},
                        {"army": "Armee West Süd", "role": "wing"}]}]);
    let plan = json!({"war": {"land_orders": false}, "operations": ops});
    let now = 1000 * DAY;
    let mut state = State::default();
    for k in ["prep", "exec"] {
        state.done.insert(key("op_lowlands", k), now - 5 * DAY);
    }
    state.done.insert(key("op_lowlands", "room"), -24);
    state.done.insert(key("op_lowlands", "room_at"), now - DAY);
    for a in ["Army 7", "Armee West Süd", "Army 2"] {
        state.op_owned.insert(a.into(), "op_lowlands".into());
    }
    let ops = list(&plan, "operations").to_vec();
    let active = vec![("op_lowlands".to_string(), ops[0].clone())];
    // without the opening's need: no room, nothing lent
    lend_idle(&mut state, &plan, &ops, &active, &roster, &wars, now);
    let note = state.op_notes["lend"].clone();
    assert!(
        note.contains(
            "Army 1 (24): idle, no executing operation has room on its front (op_lowlands -24)"
        ),
        "{note}"
    );
    assert!(echelons(&state, "op_lowlands").is_empty());
    // the opening read Luxembourg short: 2 x 13 - 8 = 18
    state.done.insert(key("op_lowlands", "need"), 18);
    state.done.insert(key("op_lowlands", "need_at"), now);
    lend_idle(&mut state, &plan, &ops, &active, &roster, &wars, now + 1);
    let note = state.op_notes["lend"].clone();
    assert!(
        note.contains("Army 1 (24): lent to op_lowlands (room 18) as the echelon of Army 2"),
        "{note}"
    );
    assert_eq!(state.layout["echelon:op_lowlands:Army 2"], "Army 1");
}

#[test]
fn at_war_an_army_no_running_operation_owns_is_lent_to_the_one_with_room_until_its_own_starts() {
    // w96d (28 Nov 2026): Army 1 (no formation) and Army 6 (op_weser's, waiting) stood on area
    // defences while op_france's battles took more than stood there
    let roster = json!({"armies": [
        {"army": "Armee A", "division_count": 20, "states": {"10": 20}},
        {"army": "Armee B", "division_count": 14, "states": {"11": 14}},
        {"army": "Army 1", "division_count": 24, "states": {"3": 24}},
        {"army": "Army 6", "division_count": 18, "states": {"4": 18}},
        {"army": "Army 10", "division_count": 5, "states": {"5": 5}},
        {"army": "Grenz", "division_count": 6, "states": {"50": 6}}]});
    let wars = json!({"wars": {"at_war": true, "enemies": ["FRA"]},
        "borders": [{"neighbour_tag": "FRA", "own_border_states": [50], "neighbour_states": [60]}]});
    let ops = json!([
        {"id": "op_france", "enemies": ["FRA"], "stacking": {"by_width": true},
         "formations": [{"army": "Armee A", "role": "line"}, {"army": "Armee B", "role": "line"}]},
        {"id": "op_weser", "enemies": ["DEN"], "formations": [{"army": "Army 6", "role": "line"}]}]);
    let plan = json!({"war": {"land_orders": false}, "operations": ops,
        "lend": {"keep": [{"army": "Army 10", "why": "the Danish coast garrison"}]}});
    let now = 1000 * DAY;
    let mut state = State::default();
    for k in ["prep", "exec"] {
        state.done.insert(key("op_france", k), now - 5 * DAY);
    }
    state.done.insert(key("op_france", "room"), 30);
    state.done.insert(key("op_france", "room_at"), now - DAY);
    for a in ["Armee A", "Armee B"] {
        state.op_owned.insert(a.into(), "op_france".into());
    }
    let ops = list(&plan, "operations").to_vec();
    let active = vec![("op_france".to_string(), ops[0].clone())];
    lend_idle(&mut state, &plan, &ops, &active, &roster, &wars, now);
    let note = state.op_notes["lend"].clone();
    assert!(
        note.contains("Army 1 (24): lent to op_france (room 30) as the echelon of Armee B"),
        "{note}"
    );
    assert!(
        note.contains("Army 6 (18): lent to op_france (room 6) as the echelon of Armee A, until op_weser starts its prepare"),
        "{note}"
    );
    assert!(
        note.contains("Army 10 (5): kept, the Danish coast garrison"),
        "{note}"
    );
    assert!(note.contains("Grenz (6): meets an enemy"), "{note}");
    assert_eq!(state.layout["echelon:op_france:Armee B"], "Army 1");
    assert_eq!(state.op_owned["Army 6"], "op_france");
    assert!(state.done.contains_key(&key("op_france", "lent:Army 1")));
    // the loans count against the room until they are forward: nothing more is lent
    lend_idle(
        &mut state,
        &plan,
        &ops,
        &active,
        &roster,
        &wars,
        now + DAY / 2,
    );
    assert_eq!(echelons(&state, "op_france").len(), 2);
    // op_weser starts its prepare: Army 6 goes back, Army 1 stays lent
    state.done.insert(key("op_weser", "prep"), now + DAY);
    lend_idle(&mut state, &plan, &ops, &active, &roster, &wars, now + DAY);
    let note = state.op_notes["lend"].clone();
    assert!(
        note.contains("Army 6: the loan to op_france ends, its own operation op_weser has started"),
        "{note}"
    );
    assert!(!state.done.contains_key(&key("op_france", "lent:Army 6")));
    assert!(!state.op_owned.contains_key("Army 6"));
    assert_eq!(
        echelons(&state, "op_france"),
        vec![("Armee B".to_string(), "Army 1".to_string())]
    );
    // in peace nothing is lent
    let mut calm = State::default();
    let peace = json!({"wars": {"at_war": false, "enemies": []}, "borders": []});
    lend_idle(&mut calm, &plan, &ops, &active, &roster, &peace, now);
    assert!(calm.layout.is_empty());
}

// LUXEMBOURG: A SMALL ENEMY INSIDE THE OPENING (engineer 103, after w101a)

/// The Rhineland (42) borders Luxembourg (8), the Belgian Ardennes (980) and Alsace (28):
/// Panzergruppe Ost's root 59 lies along the French border, root 60 faces Belgium and Luxembourg.
fn rhineland_graph() -> Value {
    json!({"provinces": [
        graph_row(9575, 42, "plains", &[(549, 0.0), (11640, 0.0)]),
        graph_row(11640, 978, "plains", &[(549, 0.0), (9575, 0.0)]),
        graph_row(11435, 42, "forest", &[(6583, 0.0), (3488, 0.0), (3547, 0.0)]),
        graph_row(3547, 51, "plains", &[(3488, 0.0), (11435, 0.0)]),
        graph_row(6583, 8, "forest", &[(11435, 0.0)]),
        graph_row(3488, 980, "forest", &[(11435, 0.0), (3547, 0.0)]),
        graph_row(549, 28, "plains", &[(9575, 0.0), (11640, 0.0)])]})
}

fn rhineland_wars(at_war: &[&str]) -> Value {
    json!({"wars": {"enemies": at_war}, "borders": [
        {"neighbour_tag": "LUX", "own_border_states": [42], "neighbour_states": [8]},
        {"neighbour_tag": "BEL", "own_border_states": [42, 51], "neighbour_states": [980]},
        {"neighbour_tag": "FRA", "own_border_states": [42, 978], "neighbour_states": [28]}]})
}

#[test]
fn draws_spent_in_peace_do_not_hold_the_war() {
    // four draws refused in peace: spent in peace, not at war
    assert!(draws_spent(4, 0, true));
    assert!(!draws_spent(4, 0, false));
    // at war the line gets REDRAWS draws of its own
    assert!(!draws_spent(5, 1, false));
    assert!(draws_spent(6, 2, false));
    // a line drawn only at war counts as before
    assert!(!draws_spent(3, 3, false));
    assert!(draws_spent(4, 4, false));
}

#[test]
fn a_spearhead_goes_under_the_root_that_faces_its_state() {
    let game = Game::new();
    *game.graph.borrow_mut() = Some(rhineland_graph());
    let f59 =
        json!({"kind": "front", "id": 59, "line": {"states": [978, 42], "ids": [11640, 9575]}});
    let f60 =
        json!({"kind": "front", "id": 60, "line": {"states": [42, 51], "ids": [11435, 3547]}});
    assert_eq!(facing_front(&game, &[&f59, &f60], &[8]), Some(60));
    assert_eq!(facing_front(&game, &[&f59, &f60], &[28]), Some(59));
    // one root: the caller's first front
    assert_eq!(facing_front(&game, &[&f59], &[8]), None);
}

#[test]
fn a_wing_on_a_state_bordering_another_enemy_of_the_opening_takes_its_piece_at_war() {
    // w101a: Armee West Süd stood in the Rhineland against Belgium; Luxembourg, an enemy of the
    // same operation, borders the Rhineland too and had no front but the armour's
    let game = Game::new();
    *game.graph.borrow_mut() = Some(rhineland_graph());
    game.unit("Nord", |r| {
        r["plan"] = json!([{"kind": "front", "id": 61, "executing": true, "divisions": 14,
            "line": {"states": [42, 51], "ids": [3547]}, "offensives": []}]);
    });
    let mut u = unit(
        "Nord".into(),
        Role::Wing,
        &json!({"enemy": "BEL", "own_states": [42]}),
        &Value::Null,
    );
    u.enemy = "BEL".into();
    u.own_states = vec![42];
    let mut units = vec![u];
    let enemies: Vec<String> = ["BEL", "HOL", "LUX"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    // in peace: the piece is noted, no root is drawn against a country at peace
    let peace = rhineland_wars(&["FRA"]);
    widen_wings(&mut units, &enemies, &peace);
    assert_eq!(units[0].enemies, vec!["LUX".to_string()]);
    let op = json!({"id": "op", "enemies": enemies});
    let mut state = State::default();
    state.done.insert(key("op", "by_command"), 1);
    let roster = game.roster.borrow().clone();
    let out = border_fronts(
        &mut state, &game, "op", &op, &units, &roster, &peace, "l", START,
    )
    .unwrap();
    assert!(
        !game.orders().iter().any(|(n, _)| n == "hoi4_army_front"),
        "{out:?}"
    );
    assert!(state.op_notes["op:piece:Nord:LUX"].contains("when the war on LUX is on"));
    // at war with Luxembourg: a root of its own against it, on its own states
    let war = rhineland_wars(&["FRA", "BEL", "LUX"]);
    let line = border_fronts(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &war,
        "l",
        START + DAY,
    )
    .unwrap()
    .expect("a front against Luxembourg");
    assert!(line.contains("no front of it faces LUX"), "{line}");
    let front = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_front")
        .unwrap();
    assert_eq!(front.1["against"], json!("LUX"));
    assert_eq!(front.1["own_states"], json!([42]));
    assert_eq!(front.1["state_id"], json!(8));
    // a spearhead army keeps its one narrow front
    let mut spear = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "LUX"}),
        &Value::Null,
    );
    spear.own_states = vec![42];
    let mut only = vec![spear];
    widen_wings(&mut only, &enemies, &war);
    assert!(only[0].enemies.is_empty());
}

// SHED TO THE UNATTACKED (engineer 103, after w101a)

#[test]
fn a_pile_on_a_full_battle_sheds_to_the_unattacked_enemy_province_beside_it() {
    // w101a W+10: 3488 held 21 divisions for a width of 7 (7 engaged, 14 in reserve); 6583 and
    // 3500 beside them were attacked by nobody
    let game = Game::new();
    let reserve: Vec<Value> = (0..14)
        .map(|i| json!({"id": format!("r{i}"), "province": 11435, "width": 10.0}))
        .collect();
    let engaged: Vec<Value> = (0..7)
        .map(|i| json!({"id": format!("e{i}"), "province": 11436, "width": 10.0}))
        .collect();
    *game.battles.borrow_mut() = Some(json!({"list": [
        {"province": 3488, "state": 980, "hours": 30, "our_side": "attacker", "winning": "attacker",
         "width": {"attacker_max": 70.0, "attacker_engaged": 70.0, "full": true},
         "attacker": {"engaged": 7, "reserve": 14, "engaged_divisions": engaged,
                      "reserve_divisions": reserve},
         "defender": {"engaged": 2, "reserve": 0}}]}));
    let mut divs: Vec<Value> = (0..14)
        .map(|i| {
            json!({"id": format!("r{i}"), "army": "West", "template": "Inf", "province_id": 11435,
                        "organisation": 40.0 + i as f64})
        })
        .collect();
    divs.extend((0..7).map(|i| {
        json!({"id": format!("e{i}"), "army": "West", "template": "Inf",
                                      "province_id": 11436, "organisation": 30.0})
    }));
    *game.supply.borrow_mut() = Some(json!({"divisions": divs}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(3488, 980, "forest", &[(11435, 0.0), (11436, 0.0), (3500, 0.0)]),
        graph_row(3500, 980, "plains", &[(11435, 0.0), (3488, 0.0)]),
        graph_row(6583, 8, "forest", &[(11435, 0.0)]),
        graph_row(11435, 42, "forest", &[(3488, 0.0), (3500, 0.0), (6583, 0.0)]),
        graph_row(11436, 42, "plains", &[(3488, 0.0)])]}));
    let wars = json!({"wars": {"enemies": ["BEL", "LUX"]}, "borders": [
        {"neighbour_tag": "BEL", "own_border_states": [42], "neighbour_states": [980]},
        {"neighbour_tag": "LUX", "own_border_states": [42], "neighbour_states": [8]}]});
    let units = vec![unit("West".into(), Role::Wing, &Value::Null, &Value::Null)];
    let roster = game.roster.borrow().clone();
    // OFF BY DEFAULT (w101c, 28 Nov 2026): without `push.shed: true` nothing is shed
    let plain = json!({"id": "op", "enemies": ["BEL", "LUX"], "refine_days": 2});
    let mut state = State::default();
    assert!(
        stuck_push_step(&mut state, &game, "op", &plain, &units, &roster, &wars, "l", START,)
            .unwrap()
            .is_none()
    );
    assert!(game.orders().iter().all(|(n, _)| n != "hoi4_army_move"));
    let op = json!({"id": "op", "enemies": ["BEL", "LUX"], "refine_days": 2,
                    "push": {"shed": true}});
    let mut state = State::default();
    let line = stuck_push_step(
        &mut state, &game, "op", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("a shed");
    assert!(line.contains("shed:"), "{line}");
    let mv = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_move")
        .unwrap();
    // the plains beside the pile, not the battle itself; the fittest of the reserve, what one
    // direction of its width takes (70 / 20)
    assert_eq!(mv.1["province_id"], json!(3500));
    assert_eq!(mv.1["state_id"], json!(980));
    assert_eq!(mv.1["divisions"], json!(["r13", "r12", "r11"]));
    // the army's refinement cool-down holds the next shed (6583) until it is due again
    assert!(stuck_push_step(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY
    )
    .unwrap()
    .is_none());
    let line = stuck_push_step(
        &mut state,
        &game,
        "op",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + 3 * DAY,
    )
    .unwrap()
    .expect("the next shed");
    assert!(line.contains("6583"), "{line}");
    // off by the plan
    let mut state = State::default();
    let off = json!({"id": "op", "enemies": ["BEL", "LUX"], "push": {"shed": false}});
    assert!(
        stuck_push_step(&mut state, &game, "op", &off, &units, &roster, &wars, "l", START)
            .unwrap()
            .is_none()
    );
}

// FAST TEMPLATES STAY WITH THE ARMOUR (engineer 103, after w101a)

fn template_row(
    name: &str,
    columns: &[&str],
    kit: &[(&str, &[&str])],
    speeds: &[(&str, f64)],
) -> Value {
    json!({"template": name, "totals": {"width": 20.0},
           "columns": columns.iter().map(|c| json!([c, c])).collect::<Vec<_>>(),
           "units": kit.iter().map(|(u, need)| json!({"unit": u,
               "equipment_need": need.iter().map(|a| (a.to_string(), json!(10))).collect::<serde_json::Map<_, _>>()}))
               .collect::<Vec<_>>(),
           "equipment_variants": speeds.iter().map(|(a, s)| json!({"archetype": a, "variant": a,
               "per_piece_stats": {"maximum_speed": s}})).collect::<Vec<_>>()})
}

fn three_templates() -> Value {
    let kit: &[(&str, &[&str])] = &[
        ("infantry", &["infantry_equipment"]),
        ("motorized", &["infantry_equipment", "motorized_equipment"]),
        ("light_armor", &["light_tank_chassis"]),
        ("engineer", &["support_equipment"]),
    ];
    let speeds = [
        ("infantry_equipment", 4.0),
        ("motorized_equipment", 12.0),
        ("light_tank_chassis", 12.0),
        ("support_equipment", 4.0),
    ];
    json!({"templates": [
        template_row("Inf", &["infantry"], kit, &speeds),
        template_row("Mot", &["motorized"], kit, &speeds),
        template_row("Pz", &["light_armor", "motorized"], kit, &speeds)]})
}

#[test]
fn a_template_moves_at_its_slowest_battalion_s_fastest_equipment() {
    let t = three_templates();
    let rows = list(&t, "templates");
    assert_eq!(template_speed(&rows[0]), Some(4.0));
    // rifles and trucks: the trucks' speed; the engineers (support) do not count
    assert_eq!(template_speed(&rows[1]), Some(12.0));
    assert_eq!(template_speed(&rows[2]), Some(12.0));
    assert_eq!(template_speed(&json!({"template": "X"})), None);
}

#[test]
fn a_mobile_formation_keeps_its_motorised_and_sends_out_only_the_slow() {
    // w101a: the motorised divisions went out of Panzergruppe Ost into Army 2
    let game = Game::new();
    *game.templates.borrow_mut() = Some(three_templates());
    let d = |id: &str, army: &str, t: &str| (id.to_string(), army.to_string(), t.to_string());
    *game.divs.borrow_mut() = vec![
        d("p1", "Panzer", "Pz"),
        d("i1", "Panzer", "Inf"),
        d("x1", "Panzer", "Mot"),
        d("m1", "Mitte", "Inf"),
        d("s1", "Sued", "Inf"),
    ];
    let mut plan = plan();
    plan["operations"][0]["formations"][0]["divisions"] = json!({"Inf": 2});
    plan["operations"][0]["formations"][1]["divisions"] = json!({"Inf": 4});
    plan["operations"][0]["formations"][2]["divisions"] = json!({"Pz": 1});
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    let out: Vec<Value> = game
        .orders()
        .into_iter()
        .filter(|(n, a)| n == "hoi4_army_detach" && a["army"] == json!("Panzer"))
        .map(|(_, a)| a)
        .collect();
    assert_eq!(
        out.first(),
        Some(&json!({"army": "Panzer", "divisions": ["i1"], "into": "Sued"})),
        "{out:?}"
    );
    assert!(
        !out.iter()
            .any(|m| m["divisions"].as_array().unwrap().contains(&json!("x1"))),
        "{out:?}"
    );
}

#[test]
fn a_start_province_short_by_less_than_one_division_gets_no_railway() {
    // w101a: the France prepare built a railway to 3444 at 96% of its need
    let game = Game::new();
    let divisions: Vec<Value> = (0..8)
        .map(|i| json!({"id": format!("a{i}"), "army": "Mitte"}))
        .collect();
    let ids: Vec<Value> = (0..8).map(|i| json!(format!("a{i}"))).collect();
    *game.supply.borrow_mut() = Some(json!({"divisions": divisions, "provinces": [
        {"province_id": 3444, "state_id": 51, "divisions": 8, "division_ids": ids,
         "supply": 4.8, "demand": 5.0, "railway_level": 0, "flows": []}]}));
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let op = json!({"id": "op"});
    assert!(
        prepare_supply(&mut state, &game, "op", &op, &units, &roster, "l", START)
            .unwrap()
            .is_none()
    );
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_railway_build"));
    // the note still names it
    assert!(state.op_notes["op:supply_prepare"].contains("3444 (state 51): 8 divisions at 96%"));
}

#[test]
fn at_war_an_armour_front_on_another_country_s_border_piece_is_cleared_to_be_drawn_again() {
    // w101b: Army 7's one front 59 lay on the French section of the Rhineland (978, 42); its
    // spearhead into Luxembourg (8) read back NotApplied and Luxembourg fell at W+27
    let game = Game::new();
    *game.graph.borrow_mut() = Some(rhineland_graph());
    game.unit("Panzer", |r| {
        r["plan"] = json!([{"kind": "front", "id": 59, "executing": false, "divisions": 6,
            "line": {"states": [978, 42], "ids": [11640, 9575]}, "offensives": []}]);
    });
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "LUX", "own_states": [42]}),
        &Value::Null,
    );
    u.spear = true;
    let units = vec![u];
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    state.done.insert(key("op", "draw:Panzer:8"), 2 * REDRAWS);
    // in peace with Luxembourg nothing is cleared
    let peace = rhineland_wars(&["FRA"]);
    assert!(
        wrong_piece(&mut state, &game, "op", &units, &roster, &peace, "l", START)
            .unwrap()
            .is_none()
    );
    let war = rhineland_wars(&["FRA", "BEL", "LUX"]);
    let line = wrong_piece(
        &mut state,
        &game,
        "op",
        &units,
        &roster,
        &war,
        "l",
        START + DAY,
    )
    .unwrap()
    .expect("a clear");
    assert!(line.contains("none faces LUX"), "{line}");
    let clear = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_plan")
        .unwrap();
    assert_eq!(clear.1, json!({"army": "Panzer", "clear_orders": true}));
    // the peace draws are forgotten: the spearhead is drawn afresh
    assert!(!state.done.contains_key(&key("op", "draw:Panzer:8")));
    // a front that faces Luxembourg is left alone
    let game = Game::new();
    *game.graph.borrow_mut() = Some(rhineland_graph());
    game.unit("Panzer", |r| {
        r["plan"] = json!([{"kind": "front", "id": 60, "executing": false, "divisions": 6,
            "line": {"states": [42, 51], "ids": [11435, 3547]}, "offensives": []}]);
    });
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    assert!(
        wrong_piece(&mut state, &game, "op", &units, &roster, &war, "l", START)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_enemy_met_on_land_that_keeps_only_land_overseas_is_out_of_the_operation() {
    // w101b: Holland capitulated at W+3.1 with three states overseas; 82 divisions stayed facing
    // it while Belgium waited for frontage
    let mut state = State::default();
    let fought = json!({"wars": {"enemies": ["HOL", "BEL"], "no_land_front": []},
        "borders": [{"neighbour_tag": "HOL", "own_border_states": [56], "neighbour_states": [36]}]});
    assert!(!left_the_land(&mut state, "op", &fought, "HOL"));
    let gone = json!({"wars": {"enemies": ["HOL", "BEL"], "no_land_front": ["HOL"],
            "wars": [{"enemy": {"tag": "HOL"}, "enemy_capitulated": true}]},
        "borders": [{"neighbour_tag": "BEL", "own_border_states": [35], "neighbour_states": [6]}]});
    assert!(left_the_land(&mut state, "op", &gone, "HOL"));
    // an enemy never met on land (a landing's target) is not out
    let mut fresh = State::default();
    let sea = json!({"wars": {"enemies": ["ENG"], "no_land_front": ["ENG"]}, "borders": []});
    assert!(!left_the_land(&mut fresh, "op", &sea, "ENG"));
}

#[test]
fn an_enemy_that_un_capitulated_and_holds_our_border_comes_back() {
    // w150a: Belgium capitulated on day 11, came back while no operation faced it
    let border = json!([{"neighbour_tag": "BEL", "neighbour_states": [6],
        "neighbour_divisions_in_border_states": 4}]);
    let back = json!({"wars": {"wars": [{"enemy": {"tag": "BEL"}, "enemy_capitulated": false}]},
        "borders": border});
    assert!(came_back(&back, "BEL"));
    // still capitulated, or the flag unread: it stays out
    let still = json!({"wars": {"wars": [{"enemy": {"tag": "BEL"}, "enemy_capitulated": true}]},
        "borders": border});
    assert!(!came_back(&still, "BEL"));
    let unread = json!({"wars": {"wars": [{"enemy": {"tag": "BEL"}}]}, "borders": border});
    assert!(!came_back(&unread, "BEL"));
    // no division on our border: not back
    let empty = json!({"wars": {"wars": [{"enemy": {"tag": "BEL"}, "enemy_capitulated": false}]},
        "borders": [{"neighbour_tag": "BEL", "neighbour_states": [6],
            "neighbour_divisions_in_border_states": 0}]});
    assert!(!came_back(&empty, "BEL"));
}

#[test]
fn the_refinements_wait_while_the_opening_s_own_orders_do_not_stand() {
    // w101c (28 Nov 2026): three sheds went out in the declaration's burst before Army 7 executed
    // and before the rush modes; the next war turn came at W+3
    let mut roster = json!({"armies": [
        {"army": "Group", "army_group": null, "plan": [
            {"kind": "front", "executing": true, "offensives": []}]},
        {"army": "Lux", "army_group": null, "plan": [
            {"kind": "front", "executing": false, "offensives": []}]}]});
    let mut g = unit("Group".into(), Role::Group, &Value::Null, &Value::Null);
    g.enemy = "HOL".into();
    let mut l = unit("Lux".into(), Role::Mobile, &Value::Null, &Value::Null);
    l.enemy = "LUX".into();
    let units = vec![g, l];
    let at_war = vec!["HOL".to_string(), "LUX".to_string()];
    let op = json!({"id": "op", "enemies": ["HOL", "LUX"]});
    let mut state = State::default();
    state.done.insert(key("op", "war0:HOL"), START);
    state.done.insert(key("op", "war0:LUX"), START);
    // Luxembourg's army does not execute yet: the refinements wait
    assert!(opening_orders_first(
        &state,
        "op",
        &op,
        &units,
        &roster,
        &at_war,
        START + 1
    ));
    // it executes, but no mode has been read for the war yet (the mode by value is on)
    roster["armies"][1]["plan"][0]["executing"] = json!(true);
    assert!(opening_orders_first(
        &state,
        "op",
        &op,
        &units,
        &roster,
        &at_war,
        START + 1
    ));
    // both modes read: the refinements may go
    state.skip(START, "opmodeauto", "Group", 3 * DAY);
    state.skip(START, "opmodeauto", "Lux", 3 * DAY);
    assert!(!opening_orders_first(
        &state,
        "op",
        &op,
        &units,
        &roster,
        &at_war,
        START + 1
    ));
    // an attacker that never executes does not hold them past the opening's first days
    roster["armies"][1]["plan"][0]["executing"] = json!(false);
    assert!(opening_orders_first(
        &state,
        "op",
        &op,
        &units,
        &roster,
        &at_war,
        START + 1
    ));
    assert!(!opening_orders_first(
        &state,
        "op",
        &op,
        &units,
        &roster,
        &at_war,
        START + OPENING_FIRST
    ));
}

#[test]
fn every_refinement_is_counted_in_the_operation_s_ledger() {
    // one read of the [ops] notes shows which refinement moved how many divisions when
    let game = Game::new();
    let mut state = State::default();
    state.done.insert(key("op", "war0:HOL"), START);
    state.clock = START + 3 * DAY;
    order(
        &mut state,
        &game,
        "l",
        "op",
        "shed: 3 of Mitte waiting where they cannot fight attack the unattacked province 11318",
        "hoi4_army_move",
        json!({"army": "Mitte", "divisions": ["a", "b", "c"], "province_id": 11318, "state_id": 36}),
    )
    .unwrap();
    state.clock = START + 5 * DAY;
    order(
        &mut state,
        &game,
        "l",
        "op",
        "Army Group 1: 5 divisions sideways onto front 48: province 3488 holds 18 in reserve",
        "hoi4_army_plan",
        json!({"army": "Army Group 1", "assign": {"divisions": ["d", "e", "f", "g", "h"], "order": 48}}),
    )
    .unwrap();
    // the attack's own orders are not refinements
    order(
        &mut state,
        &game,
        "l",
        "op",
        "Panzer is not executing: execute",
        "hoi4_army_plan",
        json!({"army": "Panzer", "execute": true}),
    )
    .unwrap();
    let note = &state.op_notes["op:ledger"];
    assert!(note.contains("shed 1 order(s), 3 division(s)"), "{note}");
    assert!(
        note.contains("sideways 1 order(s), 5 division(s)"),
        "{note}"
    );
    assert!(note.contains("W+3.0 shed Mitte 3"), "{note}");
    assert!(note.contains("W+5.0 sideways Army Group 1 5"), "{note}");
    assert!(!note.contains("execute"), "{note}");
}

#[test]
fn a_refused_refinement_keeps_its_reason_in_the_ledger() {
    // w126a: the reason of 'peace opening Army 1 16 refused' was never shown and the text was cut
    let what = "opening: 16 of echelon Army 1 join Army 7 (before the war: 10 against the 34-40 that can stand there)";
    let line = ledger_entry(
        "peace",
        "opening",
        "Army 1",
        16,
        false,
        what,
        "false refused_by_game_check: Army 7 is at its commander's limit (24 of 24)",
    );
    assert!(
        line.starts_with("peace opening Army 1 16 refused [refused_by_game_check: Army 7 is at its commander's limit (24 of 24)]: opening: 16"),
        "{line}"
    );
    assert!(line.ends_with("..."), "{line}");
    let ok = ledger_entry(
        "W+1.0",
        "shed",
        "Mitte",
        3,
        true,
        "shed: 3",
        "true Verified",
    );
    assert_eq!(ok, "W+1.0 shed Mitte 3 ok: shed: 3");
}

// ENGINEER 109 (the West: a small enemy on day one, arrows over open ground, Belgium in days)

/// The Low Countries' provinces of o96a's graph reads (states 980, 34, 977, 6, 8, 35 and the
/// German border provinces 9522, 3444, 3547 of Rheinland 51 and 11470, 11435, 9575 of Moselland
/// 42): (province, state, terrain, width, attack, movement, forts, borders with river penalty).
type GraphRow = (
    i64,
    i64,
    &'static str,
    f64,
    f64,
    f64,
    i64,
    &'static [(i64, f64)],
);
const LOW_COUNTRIES: &[GraphRow] = &[
    (
        480,
        35,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[(6560, 0.0), (6598, 0.0)],
    ),
    (
        516,
        6,
        "urban",
        80.0,
        -0.3,
        1.2,
        0,
        &[
            (3516, -0.3),
            (3576, 0.0),
            (6560, 0.0),
            (6598, 0.0),
            (9536, 0.0),
            (13068, -0.3),
        ],
    ),
    (
        3262,
        35,
        "urban",
        80.0,
        -0.3,
        1.2,
        0,
        &[(6496, 0.0), (6598, -0.3), (9431, 0.0), (11419, 0.0)],
    ),
    (
        3444,
        51,
        "plains",
        70.0,
        0.0,
        1.0,
        1,
        &[(6500, -0.3), (9522, 0.0), (11456, 0.0), (11562, 0.0)],
    ),
    (
        3488,
        980,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3547, 0.0),
            (6537, 0.0),
            (9522, 0.0),
            (11407, 0.0),
            (11435, 0.0),
            (11470, 0.0),
            (11562, 0.0),
            (13375, 0.0),
        ],
    ),
    (
        3516,
        34,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[
            (516, -0.3),
            (9444, -0.3),
            (9536, -0.3),
            (11519, 0.0),
            (13068, 0.0),
            (13081, 0.0),
        ],
    ),
    (
        3547,
        51,
        "forest",
        60.0,
        -0.15,
        1.5,
        1,
        &[(3488, 0.0), (9522, 0.0), (11470, 0.0)],
    ),
    (
        3576,
        6,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[(516, 0.0), (6446, 0.0), (6560, 0.0), (9536, 0.0)],
    ),
    (
        6446,
        6,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[(3576, 0.0), (6560, 0.0)],
    ),
    (
        6496,
        35,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3262, 0.0),
            (6500, 0.0),
            (9574, 0.0),
            (11419, 0.0),
            (11456, -0.3),
        ],
    ),
    (
        6500,
        35,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[
            (3444, -0.3),
            (6496, 0.0),
            (9574, 0.0),
            (11456, -0.3),
            (11562, -0.3),
        ],
    ),
    (
        6537,
        980,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3488, 0.0),
            (9444, 0.0),
            (11407, 0.0),
            (11519, -0.3),
            (11562, 0.0),
        ],
    ),
    (
        6560,
        6,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[
            (480, 0.0),
            (516, 0.0),
            (3576, 0.0),
            (6446, 0.0),
            (6598, 0.0),
        ],
    ),
    (
        6583,
        8,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[(9418, 0.0), (9575, -0.3), (11435, 0.0), (13375, 0.0)],
    ),
    (
        6598,
        977,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[
            (480, 0.0),
            (516, 0.0),
            (3262, -0.3),
            (6560, 0.0),
            (9431, -0.3),
            (11419, -0.3),
            (13068, -0.3),
        ],
    ),
    (
        9418,
        980,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[(6583, 0.0), (9444, 0.0), (11407, 0.0), (13375, 0.0)],
    ),
    (
        9431,
        35,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[(3262, 0.0), (6598, -0.3)],
    ),
    (
        9444,
        980,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3516, -0.3),
            (6537, 0.0),
            (9418, 0.0),
            (11407, 0.0),
            (11519, -0.3),
            (13081, -0.3),
        ],
    ),
    (
        9522,
        51,
        "plains",
        70.0,
        0.0,
        1.0,
        1,
        &[(3444, 0.0), (3488, 0.0), (3547, 0.0), (11562, 0.0)],
    ),
    (
        9536,
        34,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[(516, 0.0), (3516, -0.3), (3576, 0.0), (13081, 0.0)],
    ),
    (
        9574,
        977,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (6496, 0.0),
            (6500, 0.0),
            (11419, 0.0),
            (11519, 0.0),
            (11562, -0.3),
            (13068, 0.0),
        ],
    ),
    (
        9575,
        42,
        "forest",
        60.0,
        -0.15,
        1.5,
        1,
        &[(6583, -0.3), (11435, -0.3), (11470, -0.3)],
    ),
    (
        11407,
        980,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3488, 0.0),
            (6537, 0.0),
            (9418, 0.0),
            (9444, 0.0),
            (13375, 0.0),
        ],
    ),
    (
        11419,
        977,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3262, 0.0),
            (6496, 0.0),
            (6598, -0.3),
            (9574, 0.0),
            (13068, 0.0),
        ],
    ),
    (
        11435,
        42,
        "forest",
        60.0,
        -0.15,
        1.5,
        1,
        &[
            (3488, 0.0),
            (6583, 0.0),
            (9575, -0.3),
            (11470, 0.0),
            (13375, 0.0),
        ],
    ),
    (
        11456,
        35,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[(3444, 0.0), (6496, -0.3), (6500, -0.3)],
    ),
    (
        11470,
        42,
        "forest",
        60.0,
        -0.15,
        1.5,
        1,
        &[(3488, 0.0), (3547, 0.0), (9575, -0.3), (11435, 0.0)],
    ),
    (
        11519,
        34,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[
            (3516, 0.0),
            (6537, -0.3),
            (9444, -0.3),
            (9574, 0.0),
            (11562, -0.3),
            (13068, 0.0),
        ],
    ),
    (
        11562,
        35,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3444, 0.0),
            (3488, 0.0),
            (6500, -0.3),
            (6537, 0.0),
            (9522, 0.0),
            (9574, -0.3),
            (11519, -0.3),
        ],
    ),
    (
        13068,
        977,
        "plains",
        70.0,
        0.0,
        1.0,
        0,
        &[
            (516, -0.3),
            (3516, 0.0),
            (6598, -0.3),
            (9574, 0.0),
            (11419, 0.0),
            (11519, 0.0),
        ],
    ),
    (
        13081,
        34,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[(3516, 0.0), (9444, -0.3), (9536, 0.0)],
    ),
    (
        13375,
        8,
        "forest",
        60.0,
        -0.15,
        1.5,
        0,
        &[
            (3488, 0.0),
            (6583, 0.0),
            (9418, 0.0),
            (11407, 0.0),
            (11435, 0.0),
        ],
    ),
];

fn low_countries() -> Value {
    let rows: Vec<Value> = LOW_COUNTRIES
        .iter()
        .map(|(p, s, t, w, a, m, f, b)| {
            json!({"province": p, "state_id": s, "terrain": t, "combat_width": w,
                   "combat_support_width": w / 2.0, "attack_modifier": a, "movement_cost": m,
                   "forts_in_history": if *f > 0 { json!([{"building": "bunker", "level": f}]) } else { json!([]) },
                   "borders": b.iter().map(|(q, r)| if *r < 0.0 {
                       json!({"province": q, "river": "small", "river_share": 1.0, "river_attack_penalty": r})
                   } else {
                       json!({"province": q, "river": null, "river_share": 0.0})
                   }).collect::<Vec<_>>()})
        })
        .collect();
    json!({"provinces": rows})
}

#[test]
fn an_arrow_through_one_forest_choke_is_capped_or_redrawn_over_the_open_way_in() {
    let g = ground::read_graph(&low_countries());
    let states = |ss: &[i64]| -> HashSet<i64> {
        g.iter()
            .filter(|(_, r)| ss.contains(&r.state))
            .map(|(p, _)| *p)
            .collect()
    };
    // w101b, the prepare: Armee West Süd's front on Moselland 42 (11470, 11435, 9575), its
    // offensive [980, 34] routed by the game through the Ardennes forest 3488 into Wallonia
    let ours: HashSet<i64> = [11470, 11435, 9575].into();
    let theirs = states(&[980, 34, 977, 6, 8]);
    let goal: HashSet<i64> = [34].into();
    let path = [11470, 3488, 6537, 11519];
    let judged = arrow_ground(&g, &path, &ours, &theirs, &goal, 24.0, &ground::INFANTRY);
    // every way in from Moselland is forest (3488, Luxembourg's 6583 and 13375): no open way,
    // the army keeps what the choke carries from its two sides (11470, 11435)
    let Some(ArrowGround::Cap(entry, carries)) = judged else {
        panic!("{judged:?}");
    };
    assert_eq!(entry, 3488);
    assert!((3..=9).contains(&carries), "{carries}");
    // an arrow entering over open ground is left as it is
    let open_path = [6560, 3576];
    let dutch: HashSet<i64> = [480].into();
    assert_eq!(
        arrow_ground(
            &g,
            &open_path,
            &dutch,
            &theirs,
            &[6].into(),
            24.0,
            &ground::INFANTRY
        ),
        None
    );
    // after Holland: the group's front also holds Dutch Brabant (480 plains, 11562 forest, 6500
    // plains): the open way in is Brabant's plains into Antwerp and Flanders, the arrow through
    // 3488 is redrawn over it, no forest on the new target's first step
    let ours: HashSet<i64> = [9522, 3444, 11562, 6500, 480].into();
    let theirs = states(&[980, 34, 977, 6]);
    let path = [9522, 3488, 6537, 11519, 3516];
    let judged = arrow_ground(&g, &path, &ours, &theirs, &goal, 24.0, &ground::INFANTRY);
    let Some(ArrowGround::Redraw(way)) = judged else {
        panic!("{judged:?}");
    };
    assert!([6560, 6598].contains(&way[0]), "{way:?}");
    assert!(!ground::rough(&g[&way[0]]));
    assert_eq!(g[way.last().unwrap()].state, 34, "{way:?}");
    assert!(!way.contains(&3488), "{way:?}");
}

/// A theatre answering the opening's reads: Luxembourg (state 8: 6583, 13375 forest) between
/// Moselland 42 and French Lorraine 28 (9559, 3560 beside 6583).
struct Opening {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for Opening {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_states" if args["query"] == json!("LUX") => {
                json!({"states": [{"state_id": 8, "controller": "LUX"}]})
            }
            "hoi4_province_graph" => json!({"provinces": [
                graph_row(6583, 8, "forest", &[(13375, 0.0), (11435, 0.0), (9559, 0.0)]),
                graph_row(13375, 8, "forest", &[(6583, 0.0), (11435, 0.0)]),
                graph_row(9559, 28, "plains", &[(6583, 0.0), (3560, 0.0)]),
                graph_row(3560, 28, "plains", &[(9559, 0.0)]),
                graph_row(11435, 42, "forest", &[(6583, 0.0), (13375, 0.0)])]}),
            "hoi4_supply" => json!({"divisions": (0..24)
                .map(|i| json!({"id": format!("e{i}"), "army": "Army 1", "organisation": 70.0}))
                .collect::<Vec<_>>()}),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn w10f_an_idle_army_on_a_hold_front_facing_forts_attacks_only_carefully() {
    // w10f (5 Dec 2026): Armee Süd, Nord and Mitte joined the hold's front at 28 after the Low
    // Countries and single divisions attacked the Maginot four times
    let game = Game::new();
    let plan = json!({"war": {"land_orders": false}});
    let op = json!({"id": "op_france", "holds": [{"id": "maginot", "facing": ["FRA"],
        "click_state": 28, "armies": []}]});
    let active = vec![("op_france".to_string(), op)];
    let wars = json!({"wars": {"enemies": ["FRA"]}, "borders": [
        {"neighbour_tag": "FRA", "neighbour_states": [28], "own_border_states": [978]}]});
    let idle = |orders: i64| {
        json!({"armies": [{"army": "Other", "division_count": 10, "commander": "x",
            "battle_plan_orders": orders, "plan": [], "states": {"978": 3}}]})
    };
    let mut state = State::default();
    let now = START;
    let line = idle_holds(&mut state, &game, &plan, &active, &idle(0), &wars, "l", now)
        .unwrap()
        .unwrap();
    assert!(line.contains("joins its front at 28"), "{line}");
    // with its front standing it goes careful, once
    let line = idle_holds(
        &mut state,
        &game,
        &plan,
        &active,
        &idle(1),
        &wars,
        "l",
        now + 1,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("careful, it never attacks them"), "{line}");
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_plan" && a["mode"] == json!("careful")));
    assert_eq!(
        idle_holds(
            &mut state,
            &game,
            &plan,
            &active,
            &idle(1),
            &wars,
            "l",
            now + 2 * DAY
        )
        .unwrap(),
        None
    );
}

#[test]
fn w10f_the_fronts_other_enemy_is_faced_by_the_same_armies() {
    // w10f (5 Dec 2026): op_lowlands' one front faced HOL with BEL as its other enemy; the
    // opening read 'BEL before the war: 0 divisions facing it' and sized nothing for Belgium
    let roster = json!({"armies": [
        {"army": "Army 2", "army_group": "Army Group 1", "division_count": 10,
         "division_limit": 24, "states": {"51": 10}}],
        "army_groups": [{"army_group": "Army Group 1"}]});
    let wars = json!({"wars": {"at_war": true, "enemies": ["FRA"]}, "borders": []});
    let op = json!({"id": "op_lowlands", "enemies": ["BEL", "HOL"],
        "opening": {"deadline_days": {"BEL": 16}, "ratio": 2},
        "formations": [{"army": "Army 2", "role": "line"}]});
    let group = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "HOL", "enemies": ["BEL"]}),
        &Value::Null,
    );
    let mut line = unit("Army 2".into(), Role::Line, &Value::Null, &Value::Null);
    line.enemy = "HOL".into();
    let units = vec![group, line];
    let now = 1000 * DAY;
    let mut state = State::default();
    state
        .done
        .insert(key("op_lowlands", "prep"), now - 30 * DAY);
    let game = Opening {
        calls: RefCell::new(vec![]),
    };
    let at_war = vec!["FRA".to_string()];
    opening_prewar(
        &mut state,
        &game,
        "op_lowlands",
        &op,
        &units,
        &roster,
        &wars,
        &at_war,
        "l",
        now,
    )
    .unwrap();
    let note = state.op_notes["op_lowlands:opening:BEL"].clone();
    assert!(
        note.contains("BEL before the war: 10 divisions facing it") && note.contains("(Army 2)"),
        "{note}"
    );
}

#[test]
fn before_the_war_a_small_enemy_s_army_is_filled_by_what_its_allies_can_bring_in() {
    // w101b (28 Nov 2026): Luxembourg showed 1 division at W+0 and the opening sent nothing (8
    // against 1); the French walked in from Lorraine, 7 by W+1.5 and 15 by W+6; Army 1's 16
    // joined Army 7 only at W+2.6. Before the war the French 35 in Lorraine 28 border Luxembourg
    let roster = json!({"armies": [
        {"army": "Army 7", "division_count": 8, "division_limit": 24, "states": {"42": 8}},
        {"army": "Armee West Süd", "division_count": 14, "division_limit": 24, "states": {"42": 14}},
        {"army": "Army 2", "division_count": 10, "states": {"51": 10}},
        {"army": "Army 1", "division_count": 24, "states": {"68": 24}}]});
    let wars = json!({"wars": {"at_war": true, "enemies": ["FRA", "ENG"]}, "borders": [
        {"neighbour_tag": "FRA", "hostile": true, "hostile_divisions_in_border_states": 35,
         "neighbour_states": [28], "own_border_states": [42, 978]},
        {"neighbour_tag": "LUX", "hostile": false, "hostile_divisions_in_border_states": 0,
         "neighbour_divisions_in_border_states": null,
         "neighbour_states": [8], "own_border_states": [42]}]});
    let ops = json!([
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"], "stacking": {"by_width": true},
         "opening": {"deadline_days": {"LUX": 4}, "ratio": 2},
         "formations": [{"army": "Army 2", "role": "line"},
                        {"army": "Army 7", "role": "mobile"},
                        {"army": "Armee West Süd", "role": "wing"}]}]);
    let plan = json!({"war": {"land_orders": false}, "operations": ops});
    let op = &list(&plan, "operations")[0];
    let mut lux = unit(
        "Army 7".into(),
        Role::Mobile,
        &json!({"enemy": "LUX"}),
        &Value::Null,
    );
    lux.enemy = "LUX".into();
    let mut wing = unit(
        "Armee West Süd".into(),
        Role::Wing,
        &Value::Null,
        &Value::Null,
    );
    wing.enemy = "BEL".into();
    wing.enemies = vec!["LUX".into()];
    let mut line = unit("Army 2".into(), Role::Line, &Value::Null, &Value::Null);
    line.enemy = "HOL".into();
    let units = vec![lux, wing, line];
    let now = 1000 * DAY;
    let mut state = State::default();
    state
        .done
        .insert(key("op_lowlands", "prep"), now - 30 * DAY);
    state
        .done
        .insert(key("op_lowlands", "asm:Army 7"), now - 20 * DAY);
    for a in ["Army 7", "Armee West Süd", "Army 2"] {
        state.op_owned.insert(a.into(), "op_lowlands".into());
    }
    let game = Opening {
        calls: RefCell::new(vec![]),
    };
    state.op_acting = true;
    // 1. the threat before the war: the French in reach, the need is what Army 7 can still take
    let at_war = vec!["FRA".to_string(), "ENG".to_string()];
    let out = opening_prewar(
        &mut state,
        &game,
        "op_lowlands",
        op,
        &units,
        &roster,
        &wars,
        &at_war,
        "l",
        now,
    )
    .unwrap();
    let note = state.op_notes["op_lowlands:opening:LUX"].clone();
    assert!(
        note.contains("before the war: 8 divisions facing it against 35"),
        "{note}"
    );
    assert!(
        note.contains("35 of FRA can step in from state 28 in about 18 h"),
        "{note}"
    );
    assert!(note.contains("SHORT"), "{note}");
    assert_eq!(state.done[&key("op_lowlands", "need")], 16, "{out:?}");
    assert_eq!(state.done[&key("op_lowlands", "opening:bar:LUX")], 18);
    // 2. the preparing operation borrows the idle Army 1 for that need (never for width)
    let ops_v = list(&plan, "operations").to_vec();
    let active = vec![("op_lowlands".to_string(), ops_v[0].clone())];
    lend_idle(&mut state, &plan, &ops_v, &active, &roster, &wars, now);
    let lend = state.op_notes["lend"].clone();
    assert!(
        lend.contains("Army 1 (24): lent to op_lowlands (room 16)"),
        "{lend}"
    );
    // 2b. w169b: once the stacking thinned ANY army of the operation on the start line before
    // the war, no echelon is filled into another army there (it would stand on the same
    // overfull provinces again); the echelon waits for the feed at war
    state
        .done
        .insert(key("op_lowlands", "thinned:Armee West Süd"), now);
    let out = opening_prewar(
        &mut state,
        &game,
        "op_lowlands",
        op,
        &units,
        &roster,
        &wars,
        &at_war,
        "l",
        now + DAY / 4,
    )
    .unwrap();
    assert!(out.is_none(), "{out:?}");
    assert!(
        !game
            .calls
            .borrow()
            .iter()
            .any(|(n, _)| n == "hoi4_army_detach"),
        "{:?}",
        game.calls.borrow()
    );
    assert!(
        state.op_notes["op_lowlands:opening:LUX"].contains("full for width"),
        "{:?}",
        state.op_notes
    );
    state
        .done
        .remove(&key("op_lowlands", "thinned:Armee West Süd"));
    // 3. the next reading fills Army 7, the army made for Luxembourg, to its limit before the war
    let out = opening_prewar(
        &mut state,
        &game,
        "op_lowlands",
        op,
        &units,
        &roster,
        &wars,
        &at_war,
        "l",
        now + DAY / 2,
    )
    .unwrap()
    .unwrap_or_default();
    assert!(out.contains("16 of echelon Army 1 join Army 7"), "{out}");
    let detach = game
        .calls
        .borrow()
        .iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .map(|(_, a)| a.clone())
        .unwrap_or_else(|| panic!("{out} {:?}", game.calls.borrow()));
    assert_eq!(detach["into"], json!("Army 7"));
    assert_eq!(detach["divisions"].as_array().unwrap().len(), 16);
}

#[test]
fn a_spent_enemy_s_line_counts_as_taken_and_its_units_turn_on_the_next_enemy() {
    // w101b W+5.7 (28 Nov 2026): Holland had capitulated (W+3.1) and kept a corner of Brabant 35
    // behind the Belgian line (owns 5 states, controls 3); 5 divisions seen in its border states,
    // 56 facing it; the group's line stayed on Holland's 35 and 7 until it stalled at W+21
    assert!(spent_reading(true, 56, 5.0, 2.0));
    // W+2: 13 seen against 56: not spent
    assert!(!spent_reading(true, 56, 13.0, 2.0));
    // Luxembourg at W+22: 24 against 3, but it holds all its land: never spent while it does
    assert!(!spent_reading(false, 24, 3.0, 2.0));
    let roster = json!({"armies": [
        {"army": "Army 3", "army_group": "Army Group 2", "division_count": 28},
        {"army": "Army 4", "army_group": "Army Group 2", "division_count": 28},
        {"army": "Armee West Süd", "army_group": null, "division_count": 22}],
        "army_groups": [{"army_group": "Army Group 2", "plan": []}]});
    let mut g = unit(
        "Army Group 2".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    g.enemy = "HOL".into();
    g.enemies = vec!["BEL".into()];
    let l3 = unit("Army 3".into(), Role::Line, &Value::Null, &Value::Null);
    let l4 = unit("Army 4".into(), Role::Line, &Value::Null, &Value::Null);
    let mut w = unit(
        "Armee West Süd".into(),
        Role::Wing,
        &Value::Null,
        &Value::Null,
    );
    w.enemy = "BEL".into();
    let units = vec![g, l3, l4, w];
    let wars = json!({"wars": {"enemies": ["HOL", "BEL", "LUX"], "wars": [
        {"enemy": {"tag": "HOL"}, "enemy_land": {"states_controlled": 3, "states_owned": 5}},
        {"enemy": {"tag": "BEL"}, "enemy_land": {"states_controlled": 4, "states_owned": 4}}]},
        "borders": [
        {"neighbour_tag": "HOL", "hostile_divisions_in_border_states": 5, "neighbour_states": [35]},
        {"neighbour_tag": "BEL", "hostile_divisions_in_border_states": 18, "neighbour_states": [980]}]});
    let op = json!({"id": "op", "enemies": ["BEL", "HOL", "LUX"], "opening": {"ratio": 2}});
    let enemies: Vec<String> = vec!["BEL".into(), "HOL".into(), "LUX".into()];
    let at_war = enemies.clone();
    let mut state = State::default();
    for e in &enemies {
        state.done.insert(key("op", &format!("war0:{e}")), START);
    }
    // the first reading half a day before the second: not yet spent
    let now = START + 5 * DAY;
    assert!(
        spent_enemies(&mut state, "op", &op, &units, &roster, &wars, &enemies, &at_war, now)
            .is_empty()
    );
    let spent = spent_enemies(
        &mut state,
        "op",
        &op,
        &units,
        &roster,
        &wars,
        &enemies,
        &at_war,
        now + DAY / 2,
    );
    assert_eq!(spent, vec!["HOL".to_string()]);
    assert!(state.op_notes["op:spent:HOL"].contains("5 division(s) seen against 56 facing it"));
    // its units turn on Belgium; Holland's corner on the line counts as taken
    let mut turned = units.clone();
    hand_over_out(&mut turned, &spent, &[], &at_war, "BEL");
    assert_eq!(turned[0].enemy, "BEL");
    let game = Game::new();
    // the mock's states are Poland's unless held: the corner a gone enemy holds counts as taken
    assert!(taken_or_gone(&game, "GER", &[35, 7], &[]).is_empty());
    assert_eq!(
        taken_or_gone(&game, "GER", &[35, 7], &["POL".to_string()]),
        vec![35, 7]
    );
    // Holland fights back (what faces it falls under the ratio's force): spent no more
    let strong = json!({"wars": wars["wars"].clone(), "borders": [
        {"neighbour_tag": "HOL", "hostile_divisions_in_border_states": 40, "neighbour_states": [35]}]});
    assert!(spent_enemies(
        &mut state,
        "op",
        &op,
        &units,
        &roster,
        &strong,
        &enemies,
        &at_war,
        now + DAY
    )
    .is_empty());
}

#[test]
fn the_armour_goes_round_its_own_thrust_when_the_small_enemy_s_allies_hold_its_forest() {
    // w101c (28 Nov 2026): Luxembourg's forest 6583 held by French divisions from W+1, attacked
    // from one side by Panzergruppe Ost's armour, 2 engaged and 3 in reserve, to the end
    let game = Game::new();
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "LUX"}),
        &Value::Null,
    );
    u.enemy = "LUX".into();
    u.spear = true;
    u.line = vec![8];
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "p0", "army": "Panzer", "province_id": 420, "state_id": 42},
        {"id": "p1", "army": "Panzer", "province_id": 420, "state_id": 42},
        {"id": "p2", "army": "Panzer", "province_id": 420, "state_id": 42}]}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(420, 42, "plains", &[(6583, 0.0), (510, 0.0)]),
        graph_row(510, 51, "plains", &[(420, 0.0), (340, 0.0)]),
        graph_row(6583, 8, "forest", &[(420, 0.0), (340, 0.0)]),
        graph_row(340, 34, "plains", &[(510, 0.0), (6583, 0.0)])]}));
    let wars = json!({"wars": {"enemies": ["LUX", "BEL"]}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42]},
        {"neighbour_tag": "BEL", "neighbour_states": [34], "own_border_states": [51]}]});
    let op = json!({"id": "op", "enemies": ["LUX", "BEL"]});
    let plan = json!({"war": {"me": "GER"}});
    let at_war = vec!["LUX".to_string(), "BEL".to_string()];
    let battle = |tag: &str| {
        json!({"list": [{"province": 6583, "our_side": "attacker",
            "lines": [{"line": "terrain", "value": -0.15}],
            "attacker": {"engaged_divisions": [{"id": "p0"}],
                         "reserve_divisions": [{"id": "p1"}, {"id": "p2"}]},
            "defender": {"engaged_divisions": [{"id": "d1", "tag": tag}]}}]})
    };
    // Luxembourg's own divisions hold it: the plan's own thrust is kept
    *game.battles.borrow_mut() = Some(battle("LUX"));
    let mut state = State::default();
    state.done.insert(key("op", "spearfor:Panzer"), 8);
    armour_ground(
        &mut state,
        &game,
        &plan,
        "op",
        &op,
        &u,
        &[8],
        &wars,
        &at_war,
        START,
    );
    assert!(!state.done.contains_key(&key("op", "spearskip:Panzer:8")));
    // the French got in first: the armour leaves the forest to the infantry and goes round
    *game.battles.borrow_mut() = Some(battle("FRA"));
    let mut state = State::default();
    state.done.insert(key("op", "spearfor:Panzer"), 8);
    armour_ground(
        &mut state,
        &game,
        &plan,
        "op",
        &op,
        &u,
        &[8],
        &wars,
        &at_war,
        START,
    );
    assert!(state.done.contains_key(&key("op", "spearskip:Panzer:8")));
    let note = &state.op_notes["op:armour:Panzer"];
    assert!(note.contains("got into its rough ground first"), "{note}");
}

#[test]
fn an_army_meeting_the_enemy_where_the_borrower_already_holds_is_lent_to_it() {
    // w101b W+21..W+35 (28 Nov 2026): Armee West Süd (18), named by no later operation, stood on
    // the French border beside the Westwall hold (Armee West Nord) and Army Group 2's front,
    // "meets an enemy, holds where it stands", while op_france's battles had room for 56-60
    let roster = json!({"armies": [
        {"army": "Armee West Süd", "division_count": 18, "states": {"42": 4, "980": 6, "18": 8}},
        {"army": "Armee West Nord", "division_count": 20, "states": {"42": 10, "978": 10}},
        {"army": "Army 2", "army_group": "Army Group 2", "division_count": 24, "states": {"980": 24}},
        {"army": "Army 9", "division_count": 12, "states": {"6": 12}}],
        "army_groups": [{"army_group": "Army Group 2", "plan": [
            {"kind": "front", "id": 47, "line": {"states": [6, 980, 18]}}]}]});
    let wars = json!({"wars": {"at_war": true, "enemies": ["FRA"]}, "borders": [
        {"neighbour_tag": "FRA", "own_border_states": [42, 978, 980, 6], "neighbour_states": [18, 28]}]});
    let ops = json!([
        {"id": "op_france", "enemies": ["FRA"], "stacking": {"by_width": true},
         "formations": [{"army": "Army 2", "role": "line"}, {"army": "Army 9", "role": "mobile"}],
         "holds": [{"id": "hold_westwall", "facing": ["FRA"], "states": [978, 42],
                    "armies": [{"army": "Armee West Nord"}]}]}]);
    let plan = json!({"war": {"land_orders": false}, "operations": ops});
    let now = 1000 * DAY;
    let mut state = State::default();
    for k in ["prep", "exec"] {
        state.done.insert(key("op_france", k), now - 5 * DAY);
    }
    state.done.insert(key("op_france", "room"), 56);
    state.done.insert(key("op_france", "room_at"), now - DAY);
    for a in ["Army 2", "Army 9", "Armee West Nord", "Army Group 2"] {
        state.op_owned.insert(a.into(), "op_france".into());
    }
    let ops = list(&plan, "operations").to_vec();
    let active = vec![("op_france".to_string(), ops[0].clone())];
    lend_idle(&mut state, &plan, &ops, &active, &roster, &wars, now);
    let note = state.op_notes["lend"].clone();
    assert!(
        note.contains("Armee West Süd (18): lent to op_france (room 56) as the echelon of Army 2 (its sector is held by Armee West Nord, Army Group 2)"),
        "{note}"
    );
    // a sector nobody of the borrower covers (Lorraine 28 alone): it holds where it stands
    let mut alone = roster.clone();
    alone["armies"][0]["states"] = json!({"28": 18});
    let mut state2 = State::default();
    for k in ["prep", "exec"] {
        state2.done.insert(key("op_france", k), now - 5 * DAY);
    }
    state2.done.insert(key("op_france", "room"), 56);
    state2.done.insert(key("op_france", "room_at"), now - DAY);
    state2.op_owned = state.op_owned.clone();
    state2.op_owned.remove("Armee West Süd");
    lend_idle(&mut state2, &plan, &ops, &active, &alone, &wars, now);
    assert!(
        state2.op_notes["lend"]
            .contains("Armee West Süd (18): meets an enemy, holds where it stands"),
        "{}",
        state2.op_notes["lend"]
    );
}

#[test]
fn the_capitulation_path_takes_the_points_a_surrender_limit_asks_and_the_far_line_follows_it() {
    // France (1.20 files): surrender limit 0.8 less 0.5 of FRA_disjointed_government = 0.3;
    // Paris 50, Lille 10, Calais 15, Le Havre 10, Orleans 15 near the Belgian front, the south far
    let at = |id, vp, x, z| Far { id, vp, x, z };
    let states = [
        at(29, 10.0, 100.0, 0.0),   // Lille
        at(28, 15.0, 60.0, -40.0),  // Calais
        at(16, 50.0, 200.0, 0.0),   // Paris
        at(18, 10.0, 160.0, -60.0), // Le Havre
        at(27, 15.0, 300.0, 20.0),  // Orleans
        at(30, 20.0, 150.0, 40.0),  // Reims
        at(31, 20.0, 120.0, -20.0), // Amiens
        at(32, 20.0, 180.0, -40.0), // Rouen
        at(40, 80.0, 900.0, 0.0),   // the south
        at(41, 76.0, 950.0, 80.0),
        at(42, 80.0, 1000.0, -60.0),
    ];
    let total = 396.0;
    let path = capitulation_path((0.0, 0.0), &states, 0.3);
    let got: f64 = path.iter().map(|(_, v)| v).sum();
    assert!(got >= 0.3 * total, "{path:?}");
    let ids: Vec<i64> = path.iter().map(|(s, _)| *s).collect();
    assert!(ids.contains(&16), "{ids:?}");
    assert!(!ids.iter().any(|s| [40, 41, 42].contains(s)), "{ids:?}");
    // the limit from the plan, the base without it; the share the far line lies behind
    let op = json!({"surrender_limit": {"FRA": 0.3}});
    assert_eq!(surrender_limit(&op, "FRA"), 0.3);
    assert_eq!(surrender_limit(&op, "POL"), 0.8);
    assert!((must_fall_share(&op, &["FRA".into()]) - 0.35625).abs() < 1e-9);
    assert!((must_fall_share(&op, &["POL".into()]) - DEEP_SHARE).abs() < 1e-9);
    // the far line at France's share stays in the north; at the base it runs to the south
    let north = far_line_at((0.0, 0.0), &states, must_fall_share(&op, &["FRA".into()]));
    assert!(!north.iter().any(|s| [40, 41, 42].contains(s)), "{north:?}");
    let base = far_line_at((0.0, 0.0), &states, DEEP_SHARE);
    assert!(base.iter().any(|s| [40, 41, 42].contains(s)), "{base:?}");
}

#[test]
fn province_worth_counts_every_province_and_ten_per_victory_point() {
    // Poland, t1939n 1939.09.25 (28 Nov 2026): 110 of 134 points held (0.82) and no
    // capitulation at the base 0.8: the empty eastern provinces still count 1 each
    let rows = [
        Far {
            id: 10,
            vp: 30.0,
            x: 0.0,
            z: 0.0,
        },
        Far {
            id: 95,
            vp: 0.0,
            x: 500.0,
            z: 0.0,
        },
    ];
    let g = ground::read_graph(&json!({"provinces": [
        graph_row(1, 10, "plains", &[]),
        graph_row(2, 10, "plains", &[]),
        graph_row(3, 95, "marsh", &[]),
        graph_row(4, 95, "marsh", &[]),
        graph_row(5, 95, "marsh", &[])]}));
    let w = province_worth(&rows, &g);
    assert_eq!(w[0].vp, 302.0);
    assert_eq!(w[1].vp, 3.0);
    assert_eq!((w[1].x, w[1].id), (500.0, 95));
}

/// A forest choke in front of a group: own front 100, 101 (state 42, plains); the enemy's forest
/// 200, 201 (state 980) and the plains 300 behind them (state 34). Every way in is forest.
struct Choke {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for Choke {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_states" => json!({"states": [
                {"state_id": 980, "controller": "BEL"}, {"state_id": 34, "controller": "BEL"}]}),
            "hoi4_province_graph" => json!({"provinces": [
                graph_row(100, 42, "plains", &[(101, 0.0), (200, 0.0)]),
                graph_row(101, 42, "plains", &[(100, 0.0), (200, 0.0), (201, 0.0)]),
                graph_row(200, 980, "forest", &[(100, 0.0), (101, 0.0), (201, 0.0), (300, 0.0)]),
                graph_row(201, 980, "forest", &[(101, 0.0), (200, 0.0), (300, 0.0)]),
                graph_row(300, 34, "plains", &[(200, 0.0), (201, 0.0)])]}),
            // 12 of Army 2 on the front, 4 of Army 3 behind it
            "hoi4_supply" => json!({"divisions": (0..16)
                .map(|i| json!({"id": format!("d{i}"),
                    "army": if i < 12 { "Army 2" } else { "Army 3" },
                    "province_id": if i < 12 { 100 + (i % 2) } else { 50 }}))
                .collect::<Vec<_>>()}),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn a_group_s_arrow_through_a_choke_counts_its_own_divisions_and_detaches_from_the_member_on_it() {
    // w126a (28 Nov 2026): "Army Group 2's arrow 51 runs through the rough-ground choke 3488
    // (forest) ...: it carries 11 of 0" (a group has no army row) and the cap never acted
    let roster = json!({"armies": [
        {"army": "Army 2", "army_group": "Army Group 2", "division_count": 12},
        {"army": "Army 3", "army_group": "Army Group 2", "division_count": 4},
        {"army": "Army 5", "division_count": 6}],
        "army_groups": [{"army_group": "Army Group 2", "plan": [
            {"kind": "front", "id": 48, "executing": false,
             "line": {"ids": [100, 101], "states": [42]},
             "offensives": [{"id": 51, "divisions": 16, "executing": false,
                 "path_ids": [100, 200, 300], "path_states": [980, 34],
                 "target": {"states": [34]}}]}]}]});
    let mut group = unit(
        "Army Group 2".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    group.enemy = "BEL".into();
    let mut line = unit("Army 5".into(), Role::Line, &Value::Null, &Value::Null);
    line.enemy = "BEL".into();
    let units = vec![group.clone(), line];
    assert_eq!(unit_division_count(&roster, &group), 16);
    let game = Choke {
        calls: RefCell::new(vec![]),
    };
    let mut state = State {
        op_acting: true,
        ..State::default()
    };
    let op = json!({"id": "op_west", "choke": {}});
    let wars = json!({"wars": {"enemies": []}});
    let out = choke_step(
        &mut state, &game, "op_west", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("the surplus leaves the choke");
    assert!(out.contains("of 16"), "{out}");
    assert!(out.contains("(out of Army 2)"), "{out}");
    let calls = game.calls.borrow();
    let detach = calls
        .iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .expect("a detach");
    assert_eq!(
        detach.1["army"], "Army 2",
        "the member on the arrow's front gives"
    );
    let n = detach.1["divisions"].as_array().unwrap().len();
    assert!(n >= 3, "{n}");
}

#[test]
fn an_execute_answered_partly_executing_is_known_from_its_words() {
    // the tool's refusal and a receipt listing unexecuted orders both say the plain execute
    // cannot start the arrow; a Verified execute and other refusals do not
    assert!(partly_executing(
        "operation op_poland: Army 7 is not executing: execute: false plan_partly_executing: The army's plan executes but 1 of its orders do not: order 9 (5 divisions)"
    ));
    assert!(partly_executing(
        r#"false action_not_applied: game state now: {"army":"Army 7","executing":true,"unexecuted":[{"divisions":0,"order":386},{"divisions":5,"order":9}]}"#
    ));
    // an order without divisions is started by no restart (p129a's arrow 386): no stop for it
    assert!(!partly_executing(
        r#"false action_not_applied: game state now: {"army":"Army 7","executing":true,"unexecuted":[{"divisions":0,"order":386}]}"#
    ));
    assert!(!partly_executing(
        "execute: false plan_order_without_divisions: The army's plan executes but 1 of its orders have no divisions: order 386 (0 divisions)"
    ));
    assert!(!partly_executing(
        r#"operation op_poland: Army 7 is not executing: execute: true Verified {"executing":true,"unexecuted":[]}"#
    ));
    assert!(!partly_executing(
        "false deferred: the lanes have this tick's input"
    ));
}

#[test]
fn a_spent_restart_is_renewed_a_day_after_the_last() {
    let mut state = State::default();
    let id = "op_lowlands";
    // never seen unexecuted, no restart recorded: nothing to renew
    assert!(!restart_renewed(&state, id, "Army 7", 0, START));
    // unexecuted since START: a day later the line's restarts are renewed once
    state.done.insert(key(id, "notexec:Army 7"), START);
    assert!(!restart_renewed(&state, id, "Army 7", 0, START + DAY - 1));
    assert!(restart_renewed(&state, id, "Army 7", 0, START + DAY));
    // a restart at START + DAY: the next one a day after it
    state
        .done
        .insert(key(id, "restartat:Army 7:0"), START + DAY);
    assert!(!restart_renewed(&state, id, "Army 7", 0, START + DAY + 5));
    assert!(restart_renewed(&state, id, "Army 7", 0, START + 2 * DAY));
}

#[test]
fn the_not_executing_note_says_what_was_sent_not_executed_again() {
    let mut state = State::default();
    let mut u = unit("Army 7".into(), Role::Mobile, &Value::Null, &Value::Null);
    u.enemy = "LUX".into();
    let at_war = vec!["LUX".to_string()];
    note_not_executing(&mut state, "op", &u, true, &at_war, START);
    state.done.insert(key("op", "notexectry:Army 7"), 7);
    note_not_executing(&mut state, "op", &u, true, &at_war, START + 2 * DAY);
    let note = state.op_notes["op:notexec:Army 7"].clone();
    assert!(note.contains("NOT EXECUTING for 2.0 days"), "{note}");
    assert!(note.contains("7 execute order(s) taken since"), "{note}");
    assert!(!note.contains("executed again"), "{note}");
    // executing again clears it and the count
    note_not_executing(&mut state, "op", &u, false, &at_war, START + 3 * DAY);
    assert!(!state.op_notes.contains_key("op:notexec:Army 7"));
    assert!(!state.done.contains_key(&key("op", "notexectry:Army 7")));
}

#[test]
fn a_deferred_refinement_is_no_refusal_and_a_refused_one_keeps_its_reason() {
    let mut state = State::default();
    ledger(
        &mut state,
        "op",
        "opening",
        "Army 1",
        16,
        false,
        "opening: 16 of echelon Army 1 join Army 7 (before the war: 10 against the 35 that can stand in LUX within 4 days: under 2:1)",
        "refused_by_game_check: the army is at its commander's limit (24 of 24)",
    );
    let note = state.op_notes["op:ledger"].clone();
    assert!(
        note.contains(
            "refused [refused_by_game_check: the army is at its commander's limit (24 of 24)]"
        ),
        "{note}"
    );
    // through the order wrapper: an order deferred for want of the input is not counted
    let game = Choke {
        calls: RefCell::new(vec![]),
    };
    super::super::note_tool_input("hoi4_army_detach", true);
    state.sched.input_yield = true;
    let line = order(
        &mut state,
        &game,
        "l",
        "op",
        "assemble Panzergruppe Nord: 3 division(s) out of Army 1",
        "hoi4_army_detach",
        json!({"army": "Army 1", "divisions": ["a", "b", "c"]}),
    )
    .unwrap();
    assert!(line.contains("false deferred"), "{line}");
    assert_eq!(state.done.get(&key("op", "ledger:x:detach")), None);
    assert_eq!(state.done.get(&key("op", "ledger:k:detach")), None);
}

#[test]
fn an_opening_fill_counts_only_when_it_took_and_a_refusal_shows_in_the_note() {
    let mut state = State::default();
    state.op_notes.insert(
        "op:opening:LUX".into(),
        "operation op: LUX before the war: 10 divisions facing it ... SHORT".into(),
    );
    // deferred: nothing counted, the target not marked refined, the opening looks again at once
    state.last_ok = Some(false);
    state.skip(START, "opopen", "LUX", DAY);
    opening_sent(
        &mut state,
        "op",
        "LUX",
        "op:x:sent",
        0,
        "Army 7",
        "operation op: opening: 16 of echelon Army 1 join Army 7 (...): false deferred: the lanes have this tick's input",
        START,
    );
    assert_eq!(state.done.get("op:x:sent"), None);
    assert!(!state.skipped(START, "opopen", "LUX"));
    // refused: the reason stands in the enemy's note
    opening_sent(
        &mut state,
        "op",
        "LUX",
        "op:x:sent",
        0,
        "Army 7",
        "operation op: opening: 16 of echelon Army 1 join Army 7 (...): false refused_by_game_check: over the limit",
        START,
    );
    let note = &state.op_notes["op:opening:LUX"];
    assert!(
        note.ends_with("| refused: Army 7's fill: refused_by_game_check: over the limit"),
        "{note}"
    );
    assert_eq!(state.done.get("op:x:sent"), None);
    // taken: counted
    state.last_ok = Some(true);
    opening_sent(
        &mut state,
        "op",
        "LUX",
        "op:x:sent",
        0,
        "Army 7",
        "... true Verified",
        START,
    );
    assert_eq!(state.done.get("op:x:sent"), Some(&1));
}

/// p129a at the declaration: Army 1 (24, no general, no order over 12 states), Armee West Süd
/// (14, a general, no order), Army 3 inside Army Group 1 (the group's front is its order), Army 7
/// with its own plan.
struct Unordered {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for Unordered {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_armies" => json!({"armies": [
                {"army": "Army 1", "division_count": 24, "commander": null,
                 "states": {"5": 4, "68": 4, "66": 3}, "main_state": 5},
                {"army": "Armee West Süd", "division_count": 14, "commander": "Kesselring",
                 "states": {"75": 9, "70": 4, "978": 1}, "main_state": 75},
                {"army": "Army 3", "division_count": 20, "commander": "Hoth",
                 "army_group": "Army Group 1"},
                {"army": "Army Group 1", "division_count": 0, "battle_plan_orders": 2},
                {"army": "Army 7", "division_count": 8, "commander": "Guderian",
                 "battle_plan_orders": 2},
                {"army": "Army 8", "division_count": 0, "commander": null}]}),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn every_army_without_an_order_gets_one_before_the_declaration() {
    let tools = Unordered {
        calls: RefCell::new(Vec::new()),
    };
    let roster = tools.call("hoi4_armies", &json!({})).unwrap();
    assert_eq!(unordered_armies(&roster), vec!["Army 1", "Armee West Süd"]);
    assert_eq!(
        standing_states(army_row(&roster, "Armee West Süd").unwrap()),
        vec![75, 70, 978]
    );
    let plan = json!({});
    let mut state = State::default();
    // Army 1 has no general: the command step gets its turn (no general is read here: nothing
    // sent), then Armee West Süd holds where it stands
    let (sent, idle) = order_before_declaration(&mut state, &tools, &plan, "l", START).unwrap();
    assert_eq!(idle, vec!["Army 1", "Armee West Süd"]);
    let line = sent.expect("an order before the declaration");
    assert!(
        line.contains("Armee West Süd has no order before the declaration"),
        "{line}"
    );
    let calls = tools.calls.borrow();
    let (_, args) = calls
        .iter()
        .find(|(n, _)| n == "hoi4_army_area_defense")
        .expect("an area defence");
    assert_eq!(args["army"], "Armee West Süd");
    assert_eq!(args["states"], json!([75, 70, 978]));
    drop(calls);
    // each army is tried at most IDLE_HOLD_TRIES times
    for h in 1..=4 {
        let _ = order_before_declaration(&mut state, &tools, &plan, "l", START + h * 2).unwrap();
    }
    let sends = tools
        .calls
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_area_defense")
        .count();
    assert_eq!(sends as i64, IDLE_HOLD_TRIES);
}

#[test]
fn a_spearheads_stalled_objective_goes_to_the_attacker_that_can_take_it() {
    // p129b W+14.8: Army 7 (8 Panzer) left Warsaw (10) after 10 days; Army 2 (20) already aimed
    // at it, Army 3 (14) touched it, the group was the fallback
    let none = json!({});
    let mut spear = unit("Army 7".into(), Role::Mobile, &none, &none);
    spear.spear = true;
    let wing = unit("Army 2".into(), Role::Wing, &none, &none);
    let line = unit("Army 3".into(), Role::Line, &none, &none);
    let small = unit("Army 5".into(), Role::Line, &none, &none);
    let group = unit("Army Group 1".into(), Role::Group, &none, &none);
    let front = |states: &[i64], target: &[i64]| {
        json!([{"kind": "front", "line": {"states": states},
                "offensives": [{"target": {"states": target}}]}])
    };
    let roster = |aim2: bool| {
        let aims2: &[i64] = if aim2 { &[10, 92] } else { &[92] };
        json!({"armies": [
            {"army": "Army 7", "division_count": 8, "plan": front(&[87, 10], &[10])},
            {"army": "Army 2", "division_count": 20,
             "plan": front(&[97, 5], aims2)},
            {"army": "Army 3", "division_count": 14, "plan": front(&[87, 10], &[87])},
            {"army": "Army 5", "division_count": 4, "plan": front(&[10], &[87])}]})
    };
    let all = [&spear, &wing, &line, &small, &group];
    // an offensive already aims there: kept, no redraw
    assert_eq!(
        handoff_taker(&all, &roster(true), 10),
        Some(("Army 2".to_string(), true))
    );
    // none aims there: the attacker with most divisions whose front touches it, never the spear
    assert_eq!(
        handoff_taker(&all, &roster(false), 10),
        Some(("Army 3".to_string(), false))
    );
    // nobody touches or aims at it: the group
    assert_eq!(
        handoff_taker(&all, &roster(false), 91),
        Some(("Army Group 1".to_string(), false))
    );
    let mut state = State::default();
    state.done.insert(key("op_pol", "handoff:10"), START);
    state.done.insert(key("op_pol", "handoff:9"), START);
    state.done.insert(key("op_x", "handoff:3"), START);
    assert_eq!(handed_states(&state, "op_pol"), vec![9, 10]);
}

#[test]
fn no_second_spearhead_is_painted_beside_an_executing_one_the_game_would_not_delete() {
    // p129a: delete_order 9 NotApplied, then a new spearhead beside it took no divisions
    let (game, plan, mut state) = spear_at_war();
    *game.refuse_delete.borrow_mut() = true;
    // its executing arrow runs into 90, off its line 87-10-92
    game.unit("Panzer", |r| {
        r["plan"] = json!([{"kind": "front", "executing": true, "offensives": [
            {"id": 9, "executing": true, "divisions": 12, "target": {"states": [90]}}]}])
    });
    for hour in 0..8 {
        burst(&mut state, &game, &plan, START + 2 * DAY + hour * 3);
    }
    let panzer: Vec<(String, Value)> = game
        .orders()
        .into_iter()
        .filter(|(_, a)| a["army"] == json!("Panzer"))
        .collect();
    assert!(
        panzer.iter().any(|(_, a)| a["delete_order"] == json!(9)),
        "{panzer:?}"
    );
    assert!(
        !panzer
            .iter()
            .any(|(n, a)| n == "hoi4_army_offensive" && a["spearhead"] == json!(true)),
        "{panzer:?}"
    );
    assert!(state
        .op_notes
        .values()
        .any(|n| n.contains("would not delete: kept")));
}

/// A Low Countries line over its provinces' carry: Mitte's 20 divisions in province 9444 (state
/// 980), supply 4 of 20 (carry 8, 10 over, no other province with room); op_low hands on to
/// op_fra, whose front is own state 51 and whose wing army is WestB.
fn surplus_bed(receiver_limit: Option<i64>) -> (Game, Value, Value, Vec<Unit>, Value) {
    let game = Game::new();
    let a = ids("a", 20);
    game.unit("Mitte", |r| {
        r["plan"] = json!([]);
        r["division_count"] = json!(20);
        r["states"] = json!({"980": 20});
    });
    game.unit("WestB", |r| {
        r["division_count"] = json!(14);
        r["plan"] = json!([{"kind": "area_defense", "states": [51]}]);
        if let Some(l) = receiver_limit {
            r["division_limit"] = json!(l);
        }
    });
    *game.own.borrow_mut() = vec![(51, 0.0, 0.0), (980, 1.0, 1.0)];
    let divs: Vec<(&str, &str, f64)> = a.iter().map(|d| (d.as_str(), "Mitte", 50.0)).collect();
    *game.supply.borrow_mut() = Some(supply_read(&[(9444, 980, 4.0, 20.0, divs)]));
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_low", "enemies": ["BEL"], "on_capitulation": {"next": "op_fra"}},
        {"id": "op_fra", "enemies": ["FRA"], "front": {"enemy": "FRA", "own_states": [28, 51]},
         "formations": [{"army": "WestB", "role": "wing"}]}]});
    let op = plan["operations"][0].clone();
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    // the next operation's enemy is at war with us too: its war is due
    let wars = json!({"wars": {"enemies": ["BEL", "FRA"]},
        "borders": [{"neighbour_tag": "BEL", "neighbour_states": [6],
                     "own_border_states": [980], "uncovered_own_border_states": []}]});
    (game, plan, op, units, wars)
}

#[test]
fn a_fighting_operation_gives_no_surplus_to_a_next_operation_that_is_not_due() {
    // w155a: op_france's surplus went to op_sov, at peace with the Soviet Union
    let (game, plan, op, units, _) = surplus_bed(Some(24));
    let wars = json!({"wars": {"enemies": ["BEL"]},
        "borders": [{"neighbour_tag": "BEL", "neighbour_states": [6],
                     "own_border_states": [980], "uncovered_own_border_states": []}]});
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - 3 * DAY);
    let roster = game.roster.borrow().clone();
    for t in [START, START + DAY / 2, START + DAY, START + 2 * DAY] {
        let _ = stacking(
            &mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", t,
        );
    }
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_detach"));
    let note = state
        .op_notes
        .get("op_low:surplus")
        .cloned()
        .unwrap_or_default();
    assert!(note.contains("stay with it"), "{note}");
    // once the operation's own enemy has capitulated (the game's flag), the surplus may leave
    let next = &plan["operations"][1];
    let done = json!({"wars": {"enemies": ["BEL"],
        "wars": [{"enemy": {"tag": "BEL"}, "enemy_capitulated": true}]}});
    assert!(surplus_may_leave(&op, next, &done));
    assert!(!surplus_may_leave(&op, next, &wars));
}

#[test]
fn a_surplus_the_line_has_no_room_for_goes_into_the_next_operations_army_under_its_limit() {
    let (game, plan, op, units, wars) = surplus_bed(Some(24));
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - 3 * DAY);
    let roster = game.roster.borrow().clone();
    // the first read only counts
    assert!(
        stacking(&mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", START)
            .unwrap()
            .is_none()
    );
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_detach"));
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY / 2,
    )
    .unwrap()
    .expect("the surplus is released");
    assert!(line.contains("into WestB of op_fra"), "{line}");
    let (_, args) = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .unwrap();
    assert_eq!(args["army"], "Mitte");
    assert_eq!(args["into"], "WestB");
    // 10 over the carry, and WestB's general leads 10 more under his limit
    assert_eq!(args["divisions"].as_array().unwrap().len(), 10);
    // no new army is kept for the next operation
    assert!(surplus_armies(&state, "op_low").is_empty());
}

#[test]
fn a_surplus_with_no_receiver_forms_an_army_that_holds_the_next_operations_front() {
    // WestB's limit is unread: no division goes to it (no bare limit)
    let (game, plan, op, units, wars) = surplus_bed(None);
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - 3 * DAY);
    let roster = game.roster.borrow().clone();
    let _ = stacking(
        &mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", START,
    );
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_low",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY / 2,
    )
    .unwrap()
    .unwrap();
    assert!(line.contains("into the new army Army 9"), "{line}");
    let (_, args) = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .unwrap();
    assert!(args["into"].is_null());
    assert_eq!(surplus_armies(&state, "op_low"), vec!["Army 9"]);
    assert_eq!(joined_armies(&state, "op_fra"), vec!["Army 9"]);
    // the releasing operation keeps it until op_fra starts; it is no line army of its group
    let roster = game.roster.borrow().clone();
    assert!(owned_names(&state, &plan, &op, &roster).contains(&"Army 9".to_string()));
    assert!(!group_extras(&state, "op_low", &op, &roster).contains(&"Army 9".to_string()));
    // the new army (led) holds op_fra's front: the first of its states we control
    let mut held = None;
    for t in [START + DAY, START + 3 * DAY / 2, START + 2 * DAY] {
        let roster = game.roster.borrow().clone();
        if let Some(l) = stacking(
            &mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", t,
        )
        .unwrap()
        {
            if l.contains("holds op_fra's front") {
                held = Some(l);
                break;
            }
        }
    }
    let held = held.expect("the released army holds the next front");
    assert!(held.contains("state 51"), "{held}");
    let (_, args) = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_area_defense")
        .unwrap();
    assert_eq!(args, json!({"army": "Army 9", "states": [51]}));
    // once op_fra has started, the releasing operation lets it go
    state.done.insert(key("op_fra", "prep"), START + 3 * DAY);
    let roster = game.roster.borrow().clone();
    assert!(!owned_names(&state, &plan, &op, &roster).contains(&"Army 9".to_string()));
    assert!(
        owned_names(&state, &plan, &plan["operations"][1], &roster).contains(&"Army 9".to_string())
    );
}

#[test]
fn no_surplus_is_released_in_the_opening_or_without_a_next_operation() {
    let (game, plan, op, units, wars) = surplus_bed(Some(24));
    let mut state = State::default();
    // the war began an hour ago: its stacks belong to the opening
    state.done.insert(key("op_low", "exec"), START - 1);
    let roster = game.roster.borrow().clone();
    for t in [START, START + DAY / 2, START + DAY] {
        let _ = stacking(
            &mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", t,
        );
    }
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_detach"));
    // no next operation
    let lone = json!({"id": "op_low", "enemies": ["BEL"]});
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - 3 * DAY);
    for t in [START, START + DAY / 2, START + DAY] {
        let _ = stacking(
            &mut state, &game, &plan, "op_low", &lone, &units, &roster, &wars, "l", t,
        );
    }
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_detach"));
}

#[test]
fn an_order_without_divisions_is_given_its_fronts_divisions_or_deleted() {
    let roster = json!({"armies": [{"army": "A", "division_count": 14, "plan": [
        // p129a: a second arrow beside the executing spearhead
        {"kind": "front", "id": 1, "divisions": 8, "executing": true, "offensives": [
            {"id": 9, "divisions": 8, "executing": true},
            {"id": 386, "divisions": 0, "executing": false}]},
        // the front's only arrow, empty
        {"kind": "front", "id": 2, "divisions": 6, "executing": true, "offensives": [
            {"id": 5, "divisions": 0, "executing": false}]},
        // a front left behind with nothing on it
        {"kind": "front", "id": 3, "divisions": 0, "executing": false, "offensives": []}]}]});
    assert_eq!(
        empty_answers(&roster, "A", true),
        vec![
            EmptyAnswer::Delete(386),
            EmptyAnswer::Assign(5, 6),
            EmptyAnswer::Delete(3)
        ]
    );
    // by mouse the bar's assign is not offered: the empty arrow goes, the line redraws it
    assert_eq!(
        empty_answers(&roster, "A", false)[1],
        EmptyAnswer::Delete(5)
    );
    // an army whose only front is empty keeps it (nothing else to hold)
    let lone = json!({"armies": [{"army": "B", "plan": [
        {"kind": "front", "id": 4, "divisions": 0, "executing": false, "offensives": []}]}]});
    assert!(empty_answers(&lone, "B", true).is_empty());
}

#[test]
fn the_answer_to_an_order_without_divisions_goes_once_and_then_rests() {
    let game = Game::new();
    game.unit("Panzer", |r| {
        r["plan"] = json!([{"kind": "front", "id": 1, "divisions": 8, "executing": true,
            "offensives": [{"id": 9, "divisions": 8, "executing": true},
                           {"id": 386, "divisions": 0, "executing": false}]}]);
    });
    let u = unit("Panzer".into(), Role::Mobile, &Value::Null, &Value::Null);
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    // no answer from the tool: nothing
    assert!(empty_orders(&mut state, &game, "op_pol", &u, &roster, "l")
        .unwrap()
        .is_none());
    state.done.insert(key("op_pol", "empty:Panzer"), START);
    let line = empty_orders(&mut state, &game, "op_pol", &u, &roster, "l")
        .unwrap()
        .unwrap();
    assert!(line.contains("order 386 holds no divisions"), "{line}");
    assert_eq!(
        game.orders().last().unwrap().1,
        json!({"army": "Panzer", "delete_order": 386})
    );
    // gone in the read-back: the mark is spent
    let roster = game.roster.borrow().clone();
    assert!(empty_orders(&mut state, &game, "op_pol", &u, &roster, "l")
        .unwrap()
        .is_none());
    assert!(!state.done.contains_key(&key("op_pol", "empty:Panzer")));
    // a delete the game refuses is tried EMPTY_TRIES times, never every call
    *game.refuse_delete.borrow_mut() = true;
    game.unit("Panzer", |r| {
        r["plan"][0]["offensives"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": 400, "divisions": 0, "executing": false}));
    });
    state.done.insert(key("op_pol", "empty:Panzer"), START);
    let roster = game.roster.borrow().clone();
    let mut sent = 0;
    for _ in 0..5 {
        if empty_orders(&mut state, &game, "op_pol", &u, &roster, "l")
            .unwrap()
            .is_some()
        {
            sent += 1;
        }
    }
    assert_eq!(sent, EMPTY_TRIES);
}

#[test]
fn a_released_surplus_is_never_more_than_the_fronts_hold_beyond_their_battles() {
    let (game, plan, op, units, wars) = surplus_bed(Some(24));
    let mut state = State::default();
    state.done.insert(key("op_low", "exec"), START - 3 * DAY);
    // the capacity reading of the last day: the fronts hold 4 beyond what they take
    state.done.insert(key("op_low", "beyond:Army Group 1"), 4);
    state
        .done
        .insert(key("op_low", "beyondat:Army Group 1"), START);
    // an older reading counts no more
    state.done.insert(key("op_low", "beyond:Nord"), 30);
    state
        .done
        .insert(key("op_low", "beyondat:Nord"), START - 3 * DAY);
    assert_eq!(fronts_beyond(&state, "op_low", START + DAY / 2), Some(4));
    let roster = game.roster.borrow().clone();
    for t in [START, START + DAY / 2] {
        let _ = stacking(
            &mut state, &game, &plan, "op_low", &op, &units, &roster, &wars, "l", t,
        );
    }
    let (_, args) = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .expect("released");
    assert_eq!(args["divisions"].as_array().unwrap().len(), 4);
}

/// The game's attack defines as hoi4_army_hq answers them (1.20.1.0), over a theatre.
struct WithDefines<'a>(&'a Game);
impl Tools for WithDefines<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "hoi4_army_hq" {
            return Ok(
                json!({"defines": {"PLANNING_MAX": 0.3, "PLANNING_GAIN": 0.02,
                "PLAN_ATTACK_MIN_ORG_FACTOR_LOW": 0.85, "PLAN_ATTACK_MIN_ORG_FACTOR_MED": 0.7,
                "PLAN_ATTACK_MIN_ORG_FACTOR_HIGH": 0.45}}),
            );
        }
        self.0.call(name, args)
    }
}

/// hoi4_supply rows of Mitte's four divisions at these organisations.
fn mitte_orgs(orgs: [f64; 4]) -> Value {
    json!({"divisions": orgs.iter().enumerate()
        .map(|(i, o)| json!({"id": format!("m{i}"), "army": "Mitte", "organisation": o}))
        .collect::<Vec<_>>()})
}

/// hoi4_battles with `n` attacks of Mitte's first division, `lost` of them marked lost.
fn mitte_battles(n: usize, lost: usize) -> Value {
    json!({"list": (0..n).map(|i| {
        let (ours, theirs) = if i < lost { (10.0, 100.0) } else { (100.0, 10.0) };
        json!({"our_side": "attacker",
               "attacker": {"engaged_divisions": [{"id": "m0"}], "hours_until_broken": ours},
               "defender": {"tags": ["FRA"], "hours_until_broken": theirs}})
    }).collect::<Vec<_>>()})
}

#[test]
fn a_worn_front_losing_its_battles_rests_while_another_carries_the_attack_and_goes_on_rested() {
    // w129a (28 Nov 2026): France attacked in rush at organisation 26-36 against 60-69 in
    // Belgium, planning 0.10-0.15 against 0.25-0.38, 4-7 of 6-11 attacks marked lost
    let game = Game::new();
    for a in ["Mitte", "Nord"] {
        game.unit(a, |r| {
            r["plan_executing"] = json!(true);
            r["planning"] = json!({"mean": 0.12});
        });
    }
    let tools = WithDefines(&game);
    let plan = json!({});
    let op = json!({"id": "op_x"});
    let mut mitte = unit("Mitte".into(), Role::Wing, &Value::Null, &Value::Null);
    mitte.enemy = "FRA".into();
    let mut nord = unit("Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    nord.enemy = "FRA".into();
    let units = vec![mitte.clone(), nord];
    let at_war = vec!["FRA".to_string()];
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    let pace = |state: &mut State, now: GameHour| {
        ready_pace(
            state, &tools, &plan, "op_x", &op, &mitte, &units, &roster, &at_war, "l", now,
        )
        .unwrap()
    };
    // rested before its battles: organisation 70, nothing lost: it attacks
    *game.supply.borrow_mut() = Some(mitte_orgs([68.0, 70.0, 70.0, 72.0]));
    *game.battles.borrow_mut() = Some(mitte_battles(0, 0));
    assert_eq!(pace(&mut state, START), Paced::Go);
    // worn (its fighting half at 36.5 of 70: under the balanced 49, over the rush 31.5) and
    // losing 6 of 9 while Nord carries the attack: it stops its arrow
    *game.supply.borrow_mut() = Some(mitte_orgs([35.0, 38.0, 60.0, 65.0]));
    *game.battles.borrow_mut() = Some(mitte_battles(9, 6));
    let got = pace(&mut state, START + DAY);
    assert!(
        matches!(&got, Paced::Acted(l) if l.contains("attacking exhausted") && l.contains("rests")),
        "{got:?}"
    );
    assert!(game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_plan" && a == &json!({"army": "Mitte", "execute": false})));
    // still worn: it rests
    assert_eq!(pace(&mut state, START + 2 * DAY), Paced::Held);
    // organisation back over the careful 59.5, planning within a day of its cap: it goes on
    *game.supply.borrow_mut() = Some(mitte_orgs([62.0, 64.0, 66.0, 68.0]));
    game.unit("Mitte", |r| r["planning"] = json!({"mean": 0.29}));
    let roster = game.roster.borrow().clone();
    let got = ready_pace(
        &mut state,
        &tools,
        &plan,
        "op_x",
        &op,
        &mitte,
        &units,
        &roster,
        &at_war,
        "l",
        START + 6 * DAY,
    )
    .unwrap();
    assert_eq!(got, Paced::Go);
    assert!(!state.done.contains_key("op:op_x:readyheld:Mitte"));
    // alone (Nord not executing) and still able to attack in rush: it goes on, named
    game.unit("Nord", |r| r["plan_executing"] = json!(false));
    *game.supply.borrow_mut() = Some(mitte_orgs([35.0, 38.0, 60.0, 65.0]));
    let roster = game.roster.borrow().clone();
    let mut fresh = State::default();
    fresh.done.insert("op:op_x:orgpeak:Mitte".into(), 7000);
    let got = ready_pace(
        &mut fresh, &tools, &plan, "op_x", &op, &mitte, &units, &roster, &at_war, "l", START,
    )
    .unwrap();
    assert_eq!(got, Paced::Go);
    assert!(fresh.done.contains_key("op:op_x:exhausted:Mitte"));
    assert!(fresh.op_notes["op_x:ready:Mitte"].contains("no other front carries"));
    // without the game's defines nothing is judged
    let mut blind = State::default();
    blind.done.insert("op:op_x:orgpeak:Mitte".into(), 7000);
    assert_eq!(
        ready_pace(
            &mut blind, &game, &plan, "op_x", &op, &mitte, &units, &roster, &at_war, "l", START,
        )
        .unwrap(),
        Paced::Go
    );
}

#[test]
fn an_attack_at_war_commences_with_its_planning_near_the_cap_or_after_the_most_the_plan_allows() {
    let game = Game::new();
    game.unit("Mitte", |r| r["planning"] = json!({"mean": 0.1}));
    *game.supply.borrow_mut() = Some(mitte_orgs([70.0, 70.0, 70.0, 70.0]));
    let tools = WithDefines(&game);
    let plan = json!({"war": {"rest_max_days": 5}});
    let op = json!({"id": "op_x"});
    let mut mitte = unit("Mitte".into(), Role::Wing, &Value::Null, &Value::Null);
    mitte.enemy = "FRA".into();
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let wait = commence_wait(
        &mut state, &tools, &plan, "op_x", &op, &mitte, &roster, START,
    )
    .expect("it waits");
    assert!(wait.contains("planning 0.10 of 0.30"), "{wait}");
    // planning that stood still for days stands at the cap where it is: it commences
    assert!(commence_wait(
        &mut state,
        &tools,
        &plan,
        "op_x",
        &op,
        &mitte,
        &roster,
        START + 5 * DAY
    )
    .is_none());
    // the execute after the wait failed: the retry is not preceded by a second wait
    let fresh_planning = Game::new();
    fresh_planning.unit("Mitte", |r| r["planning"] = json!({"mean": 0.05}));
    *fresh_planning.supply.borrow_mut() = Some(mitte_orgs([70.0, 70.0, 70.0, 70.0]));
    let low = fresh_planning.roster.borrow().clone();
    assert!(commence_wait(
        &mut state,
        &WithDefines(&fresh_planning),
        &plan,
        "op_x",
        &op,
        &mitte,
        &low,
        START + 5 * DAY + 3
    )
    .is_none());
    // planning near the cap: at once
    game.unit("Mitte", |r| r["planning"] = json!({"mean": 0.29}));
    let roster = game.roster.borrow().clone();
    assert!(commence_wait(
        &mut State::default(),
        &tools,
        &plan,
        "op_x",
        &op,
        &mitte,
        &roster,
        START
    )
    .is_none());
}

#[test]
fn a_neighbours_capitulation_does_not_hold_an_operation_whose_war_is_on() {
    // w129a: op_france waited on capitulated:BEL/HOL while France had been at war since 1939
    let ops = vec![
        json!({"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"]}),
        json!({"id": "op_france", "enemies": ["FRA"]}),
    ];
    let fra = &ops[1];
    let when = json!({"all": ["at_war_with:FRA", "capitulated:BEL", "capitulated:HOL"]});
    let at_war = vec!["FRA".to_string()];
    assert_eq!(
        neighbour_free(fra, &ops, &at_war, &when),
        json!({"all": ["at_war_with:FRA"]})
    );
    assert_eq!(
        neighbour_free(fra, &ops, &at_war, &json!("capitulated:BEL")),
        Value::Null
    );
    // its own enemy's capitulation, a country no operation fights, or no war yet: as written
    assert_eq!(
        neighbour_free(fra, &ops, &at_war, &json!("capitulated:FRA")),
        json!("capitulated:FRA")
    );
    assert_eq!(
        neighbour_free(fra, &ops, &at_war, &json!("capitulated:ITA")),
        json!("capitulated:ITA")
    );
    assert_eq!(neighbour_free(fra, &ops, &[], &when), when);
    // the plan keeps its trigger with start: "trigger"
    let kept = json!({"id": "op_france", "enemies": ["FRA"], "start": "trigger"});
    assert_eq!(neighbour_free(&kept, &ops, &at_war, &when), when);
}

#[test]
fn a_finished_operations_force_joins_the_next_operation_that_attacks_already() {
    // w155a: op_lowlands ended at W+10.5 while op_france attacked; its four armies (81
    // divisions) stood on the idle-army hold's front to W+35
    let game = Game::new();
    for a in ["Mitte", "Sued", "Panzer", "Nord", "Other"] {
        game.unit(a, |r| r["division_count"] = json!(12));
    }
    let plan = json!({"war": {"me": "GER"}, "operations": [
        {"id": "op_low", "enemies": ["BEL"], "on_capitulation": {"next": "op_fra"},
         "formations": [{"army": "Mitte", "role": "line"}, {"army": "Sued", "role": "line"},
                        {"army": "Panzer", "role": "mobile"}, {"army": "Nord", "role": "wing"},
                        {"army": "Other", "role": "line"}]},
        {"id": "op_fra", "enemies": ["FRA"], "front": {"enemy": "FRA", "own_states": [42]},
         "offensive": {"target_line": [18, 29, 785]},
         "formations": [{"army": "WestB", "role": "wing"}]}]});
    let low = plan["operations"][0].clone();
    let fra = plan["operations"][1].clone();
    let roster = game.roster.borrow().clone();
    let wars = json!({"wars": {"enemies": ["BEL", "FRA"]}});
    let mut state = State::default();
    // op_fra prepares but does not attack yet: nothing is handed on (it prepares with its own)
    state.done.insert(key("op_fra", "prep"), START - 10 * DAY);
    assert!(hand_on_force(&mut state, &plan, &low, &roster, &wars, START).is_empty());
    // op_fra attacks: the whole force joins it
    state.done.insert(key("op_fra", "exec"), START - DAY);
    let mut got = hand_on_force(&mut state, &plan, &low, &roster, &wars, START);
    got.sort();
    assert_eq!(got, vec!["Mitte", "Nord", "Other", "Panzer", "Sued"]);
    assert!(owned_names(&state, &plan, &fra, &roster).contains(&"Mitte".to_string()));
    // the group whose every army joined fights as one group on its own front; the army in no
    // group as a wing of its own; op_fra's own wing is not doubled
    let taken: HashSet<String> = ["WestB".to_string()].into();
    let units = joined_units(
        &state,
        "op_fra",
        &fra,
        &roster,
        &[18, 29, 785],
        &taken,
        None,
    );
    let g = units
        .iter()
        .find(|u| u.name == "Army Group 1")
        .expect("the group fights");
    assert_eq!(g.role, Role::Wing);
    let mut m = g.members.clone();
    m.sort();
    assert_eq!(m, vec!["Mitte", "Nord", "Panzer", "Sued"]);
    assert_eq!(g.enemy, "FRA");
    assert_eq!(g.line.len(), SOLO_STATES);
    let o = units
        .iter()
        .find(|u| u.name == "Other")
        .expect("the lone army fights");
    assert!(o.members.is_empty() && o.role == Role::Wing);
    assert_eq!(units.len(), 2);
    // a handed-on army is never fed forward as an echelon of op_fra's group
    assert!(handed_force(&state, "op_fra", "Mitte"));
    // no enemy of the next operation at war: nothing is handed on
    let mut fresh = State::default();
    fresh.done.insert(key("op_fra", "prep"), START - 10 * DAY);
    fresh.done.insert(key("op_fra", "exec"), START - DAY);
    let peace = json!({"wars": {"enemies": ["BEL"]}});
    assert!(hand_on_force(&mut fresh, &plan, &low, &roster, &peace, START).is_empty());
}

#[test]
fn a_supply_hold_the_game_does_not_keep_is_void() {
    // w155a: Army Group 3 read "waits for its supply" 27 days while its front executed
    let game = Game::new();
    let roster = {
        let mut r = game.roster.borrow().clone();
        r["army_groups"][0]["plan"] =
            json!([{"kind": "front", "id": 1, "executing": true, "divisions": 20}]);
        r
    };
    let plan = json!({"war": {"me": "GER"}});
    let op = json!({"id": "op", "enemies": ["POL"], "supply": {"floor": 35}});
    let u = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "POL"}),
        &Value::Null,
    );
    let mut state = State::default();
    let hk = key("op", "supplyheld:Army Group 1");
    state.done.insert(hk.clone(), START - 5 * DAY);
    let _ = supply_pace(
        &mut state,
        &game,
        &plan,
        "op",
        &op,
        &u,
        &roster,
        &["POL".to_string()],
        "l",
        START,
    );
    let note = state
        .op_notes
        .get("op:supply:Army Group 1")
        .cloned()
        .unwrap_or_default();
    assert!(
        note.contains("the hold is void") || !state.done.contains_key(&hk),
        "{note}"
    );
    assert!(!state.done.get(&hk).is_some_and(|t| *t == START - 5 * DAY));
}

#[test]
fn the_start_line_is_thinned_in_peace_into_an_echelon_behind_it_that_goes_forward_only_at_war() {
    let game = Game::new();
    let a = ids("a", 22);
    game.unit("WestA", |r| {
        r["division_count"] = json!(22);
        r["states"] = json!({"42": 22});
    });
    // w163b 1940.05.06: 22 divisions on 9575 at 10 of their 34 supply, facing Luxembourg's forest
    let mut divs: Vec<(&str, &str, f64)> = a.iter().map(|d| (d.as_str(), "WestA", 46.0)).collect();
    divs[3].2 = 20.0;
    let mut read = supply_read(&[(9575, 42, 10.0, 34.0, divs)]);
    for d in read["divisions"].as_array_mut().unwrap() {
        d["template"] = json!("Inf");
    }
    *game.supply.borrow_mut() = Some(read);
    *game.templates.borrow_mut() =
        Some(json!({"templates": [{"template": "Inf", "totals": {"width": 24.0}}]}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(9575, 42, "plains", &[(13375, 0.0)]),
        graph_row(13375, 8, "forest", &[(9575, 0.0)])]}));
    *game.divs.borrow_mut() = a
        .iter()
        .map(|d| (d.clone(), "WestA".to_string(), "Inf".to_string()))
        .collect();
    // Nassau 55 lies behind; Westfalen 56 is another operation's start line (Holland)
    *game.own.borrow_mut() = vec![(42, 0.0, 0.0), (56, 5.0, 0.0), (55, 8.0, 0.0)];
    let op = json!({"id": "op_fra", "enemies": ["LUX"], "refine_days": 1});
    let plan = json!({"war": {"me": "GER"},
        "operations": [op.clone(), {"id": "op_low", "enemies": ["HOL"]}]});
    let wars = json!({"wars": {"enemies": []}, "borders": [
        {"neighbour_tag": "LUX", "neighbour_states": [8], "own_border_states": [42]},
        {"neighbour_tag": "HOL", "neighbour_states": [36], "own_border_states": [56]}]});
    let units = vec![unit("WestA".into(), Role::Line, &Value::Null, &Value::Null)];
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    // first read: seen once, nothing moves
    let first = stacking(
        &mut state, &game, &plan, "op_fra", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap();
    assert!(first.is_none(), "{first:?}");
    let note = state.op_notes["op_fra:width"].clone();
    assert!(note.contains("9575: 22 of 3"), "{note}");
    // second read: the forest takes three from one side: the surplus leaves, a third of the
    // army at once, the most worn first, before any war
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_fra",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY / 2,
    )
    .unwrap()
    .expect("an echelon in peace");
    assert!(line.contains("on the start line before the war"), "{line}");
    let det = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_detach")
        .unwrap();
    let moved = strings(&det.1, "divisions");
    assert_eq!(moved.len(), 7);
    assert_eq!(moved[0], "a03");
    assert_eq!(
        state.layout.get("echelon:op_fra:WestA").map(String::as_str),
        Some("Army 9")
    );
    // the echelon waits behind the line, on no start line of the plan
    game.unit("Army 9", |r| {
        r["division_count"] = json!(7);
        r["states"] = json!({"42": 7});
    });
    game.unit("WestA", |r| r["division_count"] = json!(15));
    let roster = game.roster.borrow().clone();
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_fra",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + DAY,
    )
    .unwrap()
    .expect("a station order");
    assert!(line.contains("holds its station 55"), "{line}");
    // in peace it is never fed forward, whatever room the line reads
    game.unit(
        "Army 9",
        |r| r["plan"] = json!([{"kind": "area_defense", "executing": false, "offensives": []}]),
    );
    let roster = game.roster.borrow().clone();
    let spread: Vec<SupplyRow<'_>> = (0..3)
        .map(|i| {
            (
                9575 + i as i64,
                42,
                20.0,
                1.0,
                vec![(["b0", "b1", "b2"][i], "WestA", 46.0)],
            )
        })
        .collect();
    *game.supply.borrow_mut() = Some(supply_read(&spread));
    game.calls.borrow_mut().clear();
    for t in [START + 3 * DAY, START + 4 * DAY] {
        let _ = stacking(
            &mut state, &game, &plan, "op_fra", &op, &units, &roster, &wars, "l", t,
        )
        .unwrap();
    }
    assert!(!game.orders().iter().any(|(n, _)| n == "hoi4_army_merge"));
    // at war the rested echelon goes forward into the room its line has
    state.done.insert(key("op_fra", "exec"), START + 4 * DAY);
    let line = stacking(
        &mut state,
        &game,
        &plan,
        "op_fra",
        &op,
        &units,
        &roster,
        &wars,
        "l",
        START + 5 * DAY,
    )
    .unwrap()
    .expect("a feed forward");
    assert!(line.contains("fed forward into WestA"), "{line}");
}

#[test]
fn a_line_still_assembling_is_not_thinned_in_peace_and_the_peace_key_turns_it_off() {
    let game = Game::new();
    let op = json!({"id": "op_fra", "enemies": ["LUX"]});
    let units = vec![unit("Sued".into(), Role::Line, &Value::Null, &Value::Null)];
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    // Sued has no front yet: nothing is read
    assert!(stacking(
        &mut state,
        &game,
        &json!({}),
        "op_fra",
        &op,
        &units,
        &roster,
        &json!({}),
        "l",
        START
    )
    .unwrap()
    .is_none());
    assert!(game.calls.borrow().is_empty());
    // WestA's front stands, but the plan keeps the peace thinning off
    let op = json!({"id": "op_fra", "enemies": ["LUX"], "stacking": {"peace": false}});
    let units = vec![unit("WestA".into(), Role::Line, &Value::Null, &Value::Null)];
    assert!(stacking(
        &mut state,
        &game,
        &json!({}),
        "op_fra",
        &op,
        &units,
        &roster,
        &json!({}),
        "l",
        START
    )
    .unwrap()
    .is_none());
    assert!(game.calls.borrow().is_empty());
}

#[test]
fn a_peace_echelon_station_lies_on_no_start_line() {
    let centres: HashMap<i32, (f64, f64)> = [
        (42, (0.0, 0.0)),
        (51, (2.0, 0.0)),
        (56, (5.0, 0.0)),
        (55, (8.0, 0.0)),
    ]
    .into();
    let plan = json!({"operations": [{"id": "a", "enemies": ["LUX", "BEL"]},
        {"id": "b", "enemies": ["HOL"]}]});
    let wars = json!({"borders": [
        {"neighbour_tag": "LUX", "own_border_states": [42]},
        {"neighbour_tag": "BEL", "own_border_states": [42, 51]},
        {"neighbour_tag": "HOL", "own_border_states": [51, 56]},
        {"neighbour_tag": "SWI", "own_border_states": [53]}]});
    let banned = enemy_border_states(&plan, &wars);
    assert_eq!(banned, [42, 51, 56].into());
    assert_eq!(
        rear_station(&centres, &[42, 51, 56, 55], &banned, Some(42)),
        Some(55)
    );
    assert_eq!(rear_station(&centres, &[42, 51], &banned, Some(42)), None);
}

#[test]
fn the_armour_leaves_an_enemy_another_executing_operation_is_fought_for() {
    let plan = json!({"operations": [
        {"id": "op_low", "enemies": ["BEL", "HOL"], "surrender_limit": {"BEL": 0.5, "HOL": 0.5}},
        {"id": "op_fra", "enemies": ["FRA", "LUX", "BEL"], "surrender_limit": {"FRA": 0.3}}]});
    let mut state = State::default();
    // op_lowlands not executing: Belgium is op_france's to take as well
    assert!(!fought_elsewhere(&state, &plan, "op_fra", "BEL"));
    for id in ["op_low", "op_fra"] {
        state.done.insert(key(id, "prep"), START);
        state.done.insert(key(id, "exec"), START);
    }
    assert!(fought_elsewhere(&state, &plan, "op_fra", "BEL"));
    // Luxembourg is no other operation's; Belgium stays op_lowlands' own
    assert!(!fought_elsewhere(&state, &plan, "op_fra", "LUX"));
    assert!(!fought_elsewhere(&state, &plan, "op_low", "BEL"));
    // op_lowlands done: Belgium is no longer another operation's
    state.done.insert(key("op_low", "end"), START + DAY);
    assert!(!fought_elsewhere(&state, &plan, "op_fra", "BEL"));
}

#[test]
fn the_force_handed_on_turns_on_the_capitulation_path_not_the_nearest_states_of_the_line() {
    // the northern group stands in Antwerp; the north of France (Nord 29, Picardy 785) is near,
    // Paris (16) is worth most but far; Luxembourg-side Champagne (18) lies far to the south-east
    let rows = vec![
        (29, 5.0 + 10.0 * 6.0, (10.0, 0.0)),
        (785, 4.0 + 10.0 * 3.0, (20.0, 20.0)),
        (16, 3.0 + 10.0 * 40.0, (30.0, 120.0)),
        (18, 4.0 + 10.0 * 2.0, (120.0, 60.0)),
    ];
    let line = capitulation_line(&rows, (0.0, 0.0), &HashMap::new());
    assert_eq!(line[0], 16, "Paris carries the surrender: {line:?}");
    // a far first pick takes its neighbour within reach of it, not the nearest of the line
    let near = vec![(29, 65.0, (10.0, 0.0)), (785, 34.0, (20.0, 20.0))];
    assert_eq!(
        capitulation_line(&near, (0.0, 0.0), &HashMap::new()),
        vec![29, 785]
    );
    assert!(capitulation_line(&[], (0.0, 0.0), &HashMap::new()).is_empty());
    // a stored line is what the joined force's wing attacks
    let game = Game::new();
    let mut state = State::default();
    state.done.insert(key("op_fra", "joined:Other"), START);
    state.done.insert(key("op_fra", "force:Other"), START);
    let roster = game.roster.borrow().clone();
    let op = json!({"id": "op_fra", "enemies": ["FRA"], "front": {"enemy": "FRA"}});
    let units = joined_units(
        &state,
        "op_fra",
        &op,
        &roster,
        &[980, 8],
        &HashSet::new(),
        None,
    );
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].line, vec![980, 8]);
    state.done.insert(key("op_fra", "jline:0"), 29);
    state.done.insert(key("op_fra", "jline:1"), 785);
    let units = joined_units(
        &state,
        "op_fra",
        &op,
        &roster,
        &[980, 8],
        &HashSet::new(),
        None,
    );
    assert_eq!(units[0].line, vec![29, 785]);
}

// ---- builder 183 (w169a/w169b): the new border after a capitulation, waits that gain nothing ----

#[test]
fn a_wait_for_organisation_that_stands_still_a_day_gains_nothing() {
    // w169b: Panzergruppe Ost read 19, 18, 18, 19 of the 20 it waited for, W+1.9 to W+10.3
    let (h, stalled) = org_stalled(None, 1900, START);
    assert_eq!(h, (1900, START));
    assert!(!stalled);
    let (h, stalled) = org_stalled(Some(h), 1800, START + DAY / 2);
    assert_eq!(h, (1900, START));
    assert!(!stalled, "half a day is not a day");
    let (h, stalled) = org_stalled(Some(h), 1900, START + DAY);
    assert_eq!(h, (1900, START));
    assert!(stalled, "a day without a new high");
    // a rising organisation is waited for
    let (h, stalled) = org_stalled(Some(h), 1950, START + 2 * DAY);
    assert_eq!(h, (1950, START + 2 * DAY));
    assert!(!stalled);
    // the done-memory form: cleared at the start of each wait
    let mut state = State::default();
    assert!(!org_stall_read(
        &mut state, "op", "cmorg", "PG", 19.0, START
    ));
    assert!(!org_stall_read(
        &mut state,
        "op",
        "cmorg",
        "PG",
        18.0,
        START + DAY / 2
    ));
    assert!(org_stall_read(
        &mut state,
        "op",
        "cmorg",
        "PG",
        18.4,
        START + DAY
    ));
    org_stall_clear(&mut state, "op", "cmorg", "PG");
    assert!(!org_stall_read(
        &mut state,
        "op",
        "cmorg",
        "PG",
        18.4,
        START + DAY
    ));
}

/// The Dutch-Belgian border after Holland's capitulation, w169a-like: Dutch Brabant 35 (own
/// provinces 1, 2, 3) and Dutch Limburg 36 (4) now held; Belgian Antwerp 977 (11, 12, 13) and
/// Limburg 34 (14); the German Rhineland 51 (5) borders the Belgian Ardennes 980 (15).
fn lowlands_graph() -> Value {
    json!({"provinces": [
        graph_row(1, 35, "plains", &[(2, 0.0), (11, 0.0)]),
        graph_row(2, 35, "plains", &[(1, 0.0), (3, 0.0), (12, 0.0)]),
        graph_row(3, 35, "plains", &[(2, 0.0), (4, 0.0), (13, 0.0)]),
        graph_row(4, 36, "plains", &[(3, 0.0), (5, 0.0), (14, 0.0)]),
        graph_row(5, 51, "forest", &[(4, 0.0), (15, 0.0)]),
        graph_row(11, 977, "plains", &[(1, 0.0), (12, 0.0)]),
        graph_row(12, 977, "plains", &[(2, 0.0), (11, 0.0), (13, 0.0)]),
        graph_row(13, 977, "plains", &[(3, 0.0), (12, 0.0), (14, 0.0)]),
        graph_row(14, 34, "plains", &[(4, 0.0), (13, 0.0), (15, 0.0)]),
        graph_row(15, 980, "forest", &[(5, 0.0), (14, 0.0)])]})
}

#[test]
fn the_new_border_a_capitulation_opened_is_found_and_its_front_chosen() {
    let g = ground::read_graph(&lowlands_graph());
    let held: HashSet<i64> = [35, 36].into();
    let theirs: HashSet<i64> = [977, 34, 980].into();
    // front 130 (the group's, drawn against Holland) shrank to provinces 3 and 4; front 131
    // stands on the Rhineland 5 against the Ardennes
    let f130 = json!({"kind": "front", "id": 130, "divisions": 59,
                      "line": {"states": [35, 36], "ids": [3, 4]}});
    let f131 = json!({"kind": "front", "id": 131, "divisions": 16,
                      "line": {"states": [51], "ids": [5]}});
    let gap = capitulation_gap(&g, &held, &theirs, &[f130.clone(), f131.clone()]);
    // the new border: 11, 12, 13, 14; faced 13, 14; front 130 faces most of it; the click is
    // Antwerp 977, which holds the unfaced 11 and 12
    assert_eq!(gap, Some((130, 977, 2, 4)));
    // a front along the whole new border: nothing to redraw
    let whole = json!({"kind": "front", "id": 130, "divisions": 59,
                       "line": {"states": [35, 36], "ids": [1, 2, 3, 4]}});
    assert_eq!(capitulation_gap(&g, &held, &theirs, &[whole, f131]), None);
    // no held state on that border: nothing
    assert_eq!(
        capitulation_gap(&g, &HashSet::new(), &theirs, &[f130]),
        None
    );
}

struct Capitulated {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for Capitulated {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_states" if args["query"] == json!("HOL") => json!({"states": [
                {"state_id": 35, "owner": "HOL", "controller": "GER"},
                {"state_id": 36, "owner": "HOL", "controller": "GER"},
                {"state_id": 7, "owner": "HOL", "controller": "GER"}]}),
            "hoi4_province_graph" => lowlands_graph(),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn after_a_capitulation_the_group_front_takes_the_whole_new_border_once() {
    // w169a: Holland out at W+6.5; Army Group 1's front 130 faced 2-4 of the 7 Belgian provinces
    // on the Dutch-Belgian border with 59 divisions behind 4 engaged until W+14
    let roster = json!({"armies": [], "army_groups": [{"army_group": "Army Group 1", "plan": [
        {"kind": "front", "id": 130, "divisions": 59, "executing": true, "offensives": [],
         "line": {"states": [35, 36], "ids": [3, 4]}},
        {"kind": "front", "id": 131, "divisions": 16, "executing": true, "offensives": [],
         "line": {"states": [51], "ids": [5]}}]}]});
    let wars = json!({"wars": {"enemies": ["HOL", "BEL"]}, "borders": [
        {"neighbour_tag": "BEL", "own_border_states": [35, 36, 51],
         "neighbour_states": [977, 34, 980]}]});
    let mut g = unit(
        "Army Group 1".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    g.enemy = "BEL".into();
    let fronts: Vec<Value> = orders(&roster, "Army Group 1").to_vec();
    assert_eq!(fronts.len(), 2, "{roster}");
    let game = Capitulated {
        calls: RefCell::new(vec![]),
    };
    let mut state = State::default();
    // nothing out yet: nothing redrawn
    let none =
        capitulation_redraw(&mut state, &game, "op", &g, &[], &fronts, &wars, "l", START).unwrap();
    assert!(none.is_none());
    state.done.insert(key("op", "out:HOL"), START);
    let line = capitulation_redraw(
        &mut state,
        &game,
        "op",
        &g,
        &[],
        &fronts,
        &wars,
        "l",
        START + DAY,
    )
    .unwrap()
    .expect("the front follows the new border");
    assert!(line.contains("HOL is out"), "{line}");
    let front = game
        .calls
        .borrow()
        .iter()
        .find(|(n, _)| n == "hoi4_army_front")
        .map(|(_, a)| a.clone())
        .unwrap();
    assert_eq!(front["replace_order"], json!(130));
    assert_eq!(front["against"], json!("BEL"));
    assert_eq!(front["state_id"], json!(977));
    // the out enemy's held states on the new border, not its states away from it (7)
    assert_eq!(front["own_states"], json!([35, 36]));
    // once a game day, REDRAWS tries
    assert!(capitulation_redraw(
        &mut state,
        &game,
        "op",
        &g,
        &[],
        &fronts,
        &wars,
        "l",
        START + DAY + 1
    )
    .unwrap()
    .is_none());
    let _ = capitulation_redraw(
        &mut state,
        &game,
        "op",
        &g,
        &[],
        &fronts,
        &wars,
        "l",
        START + 2 * DAY,
    );
    let n = game
        .calls
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_front")
        .count();
    assert_eq!(n, 2);
    let _ = capitulation_redraw(
        &mut state,
        &game,
        "op",
        &g,
        &[],
        &fronts,
        &wars,
        "l",
        START + 3 * DAY,
    );
    let n = game
        .calls
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_front")
        .count();
    assert_eq!(n, REDRAWS as usize);
    // the armour keeps its narrow front
    let mut a = g.clone();
    a.role = Role::Mobile;
    let mut fresh = State::default();
    fresh.done.insert(key("op", "out:HOL"), START);
    assert!(
        capitulation_redraw(&mut fresh, &game, "op", &a, &[], &fronts, &wars, "l", START)
            .unwrap()
            .is_none()
    );
}

// ---- builder 203 (w189a): the capitulation redraw for every next enemy, by roots ----

/// w189a's own readings around Belgium's capitulation (snapshot 1940.05.26.03, W+15.6): the
/// borders (FRA: own [6, 34, 42, 978], theirs [18, 28, 29, 785]; LUX: own [42], theirs [8]),
/// Army Group 2's front 157 on the Rhineland 42 (provinces 9575 and 11435, LUX 6583 before it),
/// the Belgian provinces we held in Wallonie 34 (3516, 11519) and the French ones beyond them
/// (Pas de Calais 29: 11606, 11483; Champagne 18: 3560). Adjacency is reduced to the border.
struct W189a {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for W189a {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_states" if args["query"] == json!("BEL") => json!({"states": [
                {"state_id": 6, "owner": "BEL", "controller": "GER"},
                {"state_id": 34, "owner": "BEL", "controller": "GER"},
                {"state_id": 977, "owner": "BEL", "controller": "FRA"},
                {"state_id": 980, "owner": "BEL", "controller": "FRA"}]}),
            "hoi4_states" if args["query"] == json!("HOL") => json!({"states": [
                {"state_id": 35, "owner": "HOL", "controller": "BEL"},
                {"state_id": 7, "owner": "HOL", "controller": "GER"}]}),
            "hoi4_province_graph" => json!({"provinces": [
                graph_row(9575, 42, "plains", &[(11435, 0.0), (6583, -0.3)]),
                graph_row(11435, 42, "plains", &[(9575, 0.0), (6583, 0.0)]),
                graph_row(3516, 34, "plains", &[(11519, 0.0), (11606, 0.0), (3560, 0.0)]),
                graph_row(11519, 34, "plains", &[(3516, 0.0), (11483, 0.0)]),
                graph_row(6583, 8, "forest", &[(9575, -0.3), (11435, 0.0)]),
                graph_row(11606, 29, "plains", &[(3516, 0.0), (11483, 0.0)]),
                graph_row(11483, 29, "urban", &[(11519, 0.0), (11606, 0.0)]),
                graph_row(3560, 18, "forest", &[(3516, 0.0)])]}),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn w189a_belgium_out_widens_army_group_2_to_the_french_border_at_once_and_runs_it() {
    let wars = json!({"wars": {"enemies": ["FRA", "LUX"]}, "borders": [
        {"neighbour_tag": "FRA", "own_border_states": [6, 34, 42, 978],
         "neighbour_states": [18, 28, 29, 785]},
        {"neighbour_tag": "LUX", "own_border_states": [42], "neighbour_states": [8]}]});
    let mut fronts = vec![
        json!({"kind": "front", "id": 157, "divisions": 14, "executing": true,
        "offensives": [], "line": {"states": [42], "ids": [9575, 11435]}}),
    ];
    // the group's front enemy is still Luxembourg (out only at W+20.5); Belgium is its border
    // enemy, France the operation's
    let mut g = unit(
        "Army Group 2".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    g.enemy = "LUX".into();
    g.enemies = vec!["BEL".into()];
    let op_enemies: Vec<String> = vec!["FRA".into(), "LUX".into(), "BEL".into()];
    let game = W189a {
        calls: RefCell::new(vec![]),
    };
    let mut state = State::default();
    state.done.insert(key("op_france", "out:BEL"), START);
    let line = capitulation_redraw(
        &mut state,
        &game,
        "op_france",
        &g,
        &op_enemies,
        &fronts,
        &wars,
        "l",
        START,
    )
    .unwrap()
    .expect("the day Belgium is out, not when Luxembourg falls");
    assert!(
        line.contains("BEL is out and its states [6, 34] border FRA"),
        "{line}"
    );
    assert!(line.contains("face 0 of the 3 FRA provinces"), "{line}");
    let front = game
        .calls
        .borrow()
        .iter()
        .find(|(n, _)| n == "hoi4_army_front")
        .map(|(_, a)| a.clone())
        .unwrap();
    assert_eq!(front["against"], json!("FRA"));
    assert_eq!(front["own_states"], json!([6, 34]));
    assert_eq!(
        front["state_id"],
        json!(29),
        "the state holding most of the new border"
    );
    assert_eq!(front["replace_order"], json!(157));
    // the root the backend adds reads unexecuted beside the executing 157: one execute
    fronts.push(
        json!({"kind": "front", "id": 203, "divisions": 7, "executing": false,
        "offensives": [], "line": {"states": [6, 34], "ids": [3516, 11519]}}),
    );
    let line = capitulation_redraw(
        &mut state,
        &game,
        "op_france",
        &g,
        &op_enemies,
        &fronts,
        &wars,
        "l",
        START + 2,
    )
    .unwrap()
    .expect("the new root executes");
    assert!(line.contains("stands unexecuted"), "{line}");
    let exec = game
        .calls
        .borrow()
        .iter()
        .rev()
        .find(|(n, _)| n == "hoi4_army_plan")
        .map(|(_, a)| a.clone())
        .unwrap();
    assert_eq!(exec["execute"], json!(true));
    assert_eq!(exec["army"], json!("Army Group 2"));
}

#[test]
fn w189a_holland_out_with_no_dutch_state_of_ours_on_the_belgian_border_is_noted_not_silent() {
    // w189a W+7.6..W+13.7: Holland out, Gelderland 35 held by Belgian and French divisions; the
    // Belgian border ran only from the Rhineland 42 and Moselland 51
    let wars = json!({"wars": {"enemies": ["BEL", "LUX", "FRA"]}, "borders": [
        {"neighbour_tag": "BEL", "own_border_states": [42, 51], "neighbour_states": [980]}]});
    let fronts = vec![
        json!({"kind": "front", "id": 130, "divisions": 61, "executing": true,
        "offensives": [], "line": {"states": [51], "ids": [9575]}}),
    ];
    let mut g = unit(
        "Army Group 1".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    g.enemy = "BEL".into();
    let game = W189a {
        calls: RefCell::new(vec![]),
    };
    let mut state = State::default();
    state.done.insert(key("op_lowlands", "out:HOL"), START);
    let none = capitulation_redraw(
        &mut state,
        &game,
        "op_lowlands",
        &g,
        &["BEL".into(), "HOL".into()],
        &fronts,
        &wars,
        "l",
        START,
    )
    .unwrap();
    assert!(none.is_none());
    let note = state
        .op_notes
        .get("op_lowlands:capredraw:Army Group 1")
        .expect("the wait is named");
    assert!(
        note.contains("HOL is out but none of its states on the border of BEL is ours yet"),
        "{note}"
    );
    assert!(!game
        .calls
        .borrow()
        .iter()
        .any(|(n, _)| n == "hoi4_army_front"));
}

#[test]
fn w189a_the_handed_on_force_goes_round_the_maginot_not_through_it() {
    // w189a W+27.4: the force handed on stood in the Rhineland 42 and Wallonie 34; its line
    // [16, 28] by worth over the distance put Alsace-Lorraine 28 (forts 10 on every way in from
    // 42) beside Paris 16; the casualties against France went from 50 to 96 thousand
    let fort = |p: i64, borders: &[(i64, f64)]| {
        let mut r = graph_row(p, 28, "hills", borders);
        r["forts_in_history"] = json!([{"building": "bunker", "level": 10}]);
        r
    };
    let graph = json!({"provinces": [
        graph_row(9575, 42, "plains", &[(11502, 0.0), (3516, 0.0)]),
        graph_row(3516, 34, "plains", &[(9575, 0.0), (3560, 0.0)]),
        fort(11502, &[(9575, 0.0), (549, 0.0)]),
        fort(549, &[(11502, 0.0), (3560, 0.0)]),
        graph_row(3560, 18, "plains", &[(3516, 0.0), (549, 0.0), (11606, 0.0)]),
        graph_row(11606, 16, "plains", &[(3560, 0.0)])]});
    let g = ground::read_graph(&graph);
    let allowed = |_: i64| true;
    let infrastructure = |_: i64| None;
    let enemy = |_: i64| 0.0;
    let gr = ground::Ground {
        g: &g,
        allowed: &allowed,
        infrastructure: &infrastructure,
        enemy: &enemy,
    };
    let costs = ground::state_costs(&gr, &[9575, 3516], &ground::INFANTRY);
    assert_eq!(costs[&42], 0.0);
    assert!(costs[&28] > costs[&18], "{costs:?}");
    // Paris far, Alsace-Lorraine near and rich, Champagne between them
    let rows = vec![
        (16, 509.0, (100.0, 0.0)),
        (28, 160.0, (40.0, 30.0)),
        (18, 60.0, (60.0, 10.0)),
    ];
    let by_distance = capitulation_line(&rows, (0.0, 0.0), &HashMap::new());
    assert!(
        by_distance.contains(&28),
        "the old reading: {by_distance:?}"
    );
    let by_ground = capitulation_line(&rows, (0.0, 0.0), &costs);
    assert_eq!(by_ground, vec![16, 18], "round the forts: {costs:?}");
}

// THE START LINE'S SUPPLY (builder 189, after w169a/w169b)

#[test]
fn in_peace_the_armour_s_provinces_are_held_to_their_supply_and_a_hold_leaves_the_start_line_first()
{
    // w169b 1940.05.09: 9575 (state 42, where the armour stands) fed 10.9 against 25.9 for 16:
    // the hold West Nord 5, the armour 3, the group's Army 4 7 and West Sud 1
    let mut divs: Vec<(&str, &str, f64)> = Vec::new();
    let names = [
        "h0", "h1", "h2", "h3", "h4", "p0", "p1", "p2", "a0", "a1", "a2", "a3", "a4", "a5", "a6",
        "s0",
    ];
    for (i, id) in names.iter().enumerate() {
        let army = match i {
            0..=4 => "West Nord",
            5..=7 => "Panzer",
            8..=14 => "Army 4",
            _ => "West Sud",
        };
        divs.push((*id, army, 40.0 + i as f64));
    }
    let read = supply_read(&[(9575, 42, 10.9, 25.9, divs)]);
    let line: HashSet<String> = ["Army 4", "West Sud", "Panzer"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pick: HashSet<String> = ["Army 4", "West Sud"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let holds: HashSet<String> = ["West Nord".to_string()].into();
    // the width takes 10 there: the supply (13 at half the need) is not the limit by width
    let caps: HashMap<i64, i64> = [(9575, 10)].into();
    // at war (and before this change in peace) the armour's province is thinned by width alone
    let war = stack_read_mode(&read, &line, &pick, &holds, STACK_MAX, &caps, true, false);
    assert_eq!(war.total, 6);
    assert!(war.surplus.iter().all(|(a, _)| a != "West Nord"));
    // in peace with a supply that feeds fewer than the width takes: held to the supply
    let poor = supply_read(&[(9575, 42, 6.0, 25.9, {
        let mut v = Vec::new();
        for (i, id) in names.iter().enumerate() {
            let army = match i {
                0..=4 => "West Nord",
                5..=7 => "Panzer",
                8..=14 => "Army 4",
                _ => "West Sud",
            };
            v.push((*id, army, 40.0 + i as f64));
        }
        v
    })]);
    let peace = stack_read_mode(&poor, &line, &pick, &holds, STACK_MAX, &caps, true, true);
    // carry floor(16 x 6.0 / 12.95) = 7: 9 over, at most half (8): the hold's 5 go first, then
    // the line's three most worn; never the armour
    assert_eq!(peace.total, 8);
    let hold = peace
        .surplus
        .iter()
        .find(|(a, _)| a == "West Nord")
        .map(|(_, v)| v.len());
    assert_eq!(hold, Some(5));
    let army4 = peace
        .surplus
        .iter()
        .find(|(a, _)| a == "Army 4")
        .map(|(_, v)| v.clone());
    assert_eq!(
        army4,
        Some(vec!["a0".to_string(), "a1".to_string(), "a2".to_string()])
    );
    assert!(peace.surplus.iter().all(|(a, _)| a != "Panzer"));
}

#[test]
fn a_start_province_on_the_railway_short_by_its_stack_gets_no_railway_but_a_spread_note() {
    // w169b W-1.6: 9575 and 11435 (railway 2) starved by their stack; a railway went elsewhere
    let game = Game::new();
    let mut divisions: Vec<Value> = Vec::new();
    for i in 0..16 {
        divisions.push(json!({"id": format!("a{i}"), "army": "Mitte"}));
    }
    let ids: Vec<Value> = (0..16).map(|i| json!(format!("a{i}"))).collect();
    *game.supply.borrow_mut() = Some(json!({"divisions": divisions, "provinces": [
        {"province_id": 9575, "state_id": 42, "divisions": 16, "division_ids": ids,
         "supply": 10.9, "demand": 25.9, "railway_level": 2, "flows": []}]}));
    let units = vec![unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null)];
    let roster = game.roster.borrow().clone();
    let mut state = State::default();
    let op = json!({"id": "op"});
    let line = prepare_supply(&mut state, &game, "op", &op, &units, &roster, "l", START).unwrap();
    assert!(line.is_none(), "{line:?}");
    assert!(game.orders().is_empty());
    assert!(
        state.op_notes["op:supply_prepare"].contains("short by their stack, to be spread"),
        "{}",
        state.op_notes["op:supply_prepare"]
    );
}

#[test]
fn the_armour_s_objective_holds_until_it_is_taken_or_out_of_reach() {
    // w163b (29 Nov 2026): Panzergruppe Ost's objective went 16 -> 977 -> LUX in six days under
    // a daily re-pick
    let game = Game::new();
    let mut u = unit(
        "Panzer".into(),
        Role::Mobile,
        &json!({"enemy": "POL"}),
        &Value::Null,
    );
    u.spear = true;
    *game.supply.borrow_mut() = Some(json!({"divisions": [
        {"id": "p0", "army": "Panzer", "province_id": 710, "state_id": 71}]}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(710, 71, "plains", &[(720, 0.0), (670, 0.0)]),
        graph_row(720, 72, "plains", &[(710, 0.0)]),
        graph_row(670, 67, "plains", &[(710, 0.0), (675, 0.0)]),
        graph_row(675, 67, "plains", &[(670, 0.0), (870, 0.0)]),
        graph_row(870, 87, "plains", &[(675, 0.0), (871, 0.0)]),
        graph_row(871, 87, "plains", &[(870, 0.0)])]}));
    *game.pol_rows.borrow_mut() = Some(json!([
        {"state_id": 72, "controller": "POL", "victory_points_total": 0},
        {"state_id": 87, "controller": "POL", "victory_points_total": 10}]));
    let wars = json!({"wars": {"enemies": ["POL"]}, "borders": [
        {"neighbour_tag": "POL", "neighbour_states": [72, 87], "own_border_states": [71, 67]}]});
    let op = json!({"id": "op", "enemies": ["POL"]});
    let plan = json!({"war": {"me": "GER"}});
    let at_war = vec!["POL".to_string()];
    let mut state = State::default();
    let day = |state: &mut State, n: GameHour| {
        armour_ground(
            state,
            &game,
            &plan,
            "op",
            &op,
            &u,
            &[],
            &wars,
            &at_war,
            START + n * DAY,
        );
        state.done.get(&key("op", "armourpick:Panzer")).copied()
    };
    assert_eq!(day(&mut state, 0), Some(87));
    // the reading changes (the points no longer seen): a fresh pick would be 72, the aim holds
    *game.pol_rows.borrow_mut() = Some(json!([
        {"state_id": 72, "controller": "POL", "victory_points_total": 0},
        {"state_id": 87, "controller": "POL", "victory_points_total": 0}]));
    assert_eq!(day(&mut state, 1), Some(87));
    assert!(
        state.op_notes["op:armour:Panzer"].contains("objective kept until taken"),
        "{}",
        state.op_notes["op:armour:Panzer"]
    );
    // taken: the next is chosen
    *game.held.borrow_mut() = vec![87];
    assert_eq!(day(&mut state, 2), Some(72));
}

#[test]
fn w189a_a_line_armys_clear_deferred_for_the_input_goes_later_and_a_refused_one_is_retried() {
    // w189a (4 Dec 2026): Armee West Süd's clear was marked at W+0.9 while the war's turn by
    // command deferred it; it was never sent and its bed fronts 17 and 18 (24 divisions) stood
    // unexecuted beside Army Group 2's executing front 157 to W+35
    let game = Game::new();
    game.unit("WestA", |r| {
        r["division_count"] = json!(24);
        r["plan"] = json!([{"kind": "front", "id": 17, "executing": false, "divisions": 4},
            {"kind": "front", "id": 18, "executing": false, "divisions": 20}]);
    });
    game.unit("Army Group 2", |r| {
        r["plan"] = json!([{"kind": "front", "id": 157, "executing": true, "divisions": 14}]);
    });
    let roster = game.roster.borrow().clone();
    let units = vec![unit("WestA".into(), Role::Line, &Value::Null, &Value::Null)];
    let refusing = RefuseClear(&game);
    let run = |state: &mut State, tools: &dyn Tools, at: GameHour| {
        commit_lines(
            state,
            tools,
            "op_france",
            &units,
            Some("Army Group 2"),
            &roster,
            "l",
            at,
        )
        .unwrap()
    };
    let clears = |g: &Game| {
        g.orders()
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["clear_orders"] == json!(true))
            .count()
    };
    // the input is the lanes': deferred, not marked
    let mut state = State::default();
    super::super::note_tool_input("hoi4_army_plan", true);
    state.sched.input_yield = true;
    let line = run(&mut state, &game, START).expect("the clear is offered");
    assert!(line.contains("false deferred"), "{line}");
    assert!(!state.done.contains_key(&key("op_france", "clrwar:WestA")));
    assert_eq!(clears(&game), 0);
    // the war's next input turn sends it; taken by the game, it is done for good
    state.sched.input_yield = false;
    let line = run(&mut state, &game, START + 6).expect("the clear goes");
    assert!(line.contains("WestA stands in Army Group 2"), "{line}");
    assert_eq!(clears(&game), 1);
    assert!(run(&mut state, &game, START + 6 + 2 * DAY).is_none());
    // refused by the game: tried again a day later, REDRAWS times
    let mut refused = State::default();
    assert!(run(&mut refused, &refusing, START).is_some());
    assert!(run(&mut refused, &refusing, START + DAY / 2).is_none());
    assert!(run(&mut refused, &refusing, START + DAY).is_some());
    assert!(run(&mut refused, &refusing, START + 2 * DAY).is_some());
    assert!(run(&mut refused, &refusing, START + 3 * DAY).is_none());
    // what the order layer sends of a refused order again is its own rule (a refused order waits
    // for what it depends on); the executor offered it 1 + REDRAWS times and then stopped
    assert!(clears(&game) >= 2, "{}", clears(&game));
    assert_eq!(
        refused.done.get(&key("op_france", "clrwarn:WestA")),
        Some(&REDRAWS)
    );
}

/// The game refuses every clear of an army's orders; the rest as `Game`.
struct RefuseClear<'a>(&'a Game);
impl Tools for RefuseClear<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "hoi4_army_plan" && args["clear_orders"] == json!(true) {
            self.0
                .calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            return Ok(json!({"receipt": {"status": "NotApplied"}}));
        }
        self.0.call(name, args)
    }
}

#[test]
fn w189a_the_supply_hold_waits_while_supply_rises_and_ends_when_it_stands_still() {
    // w189a (4 Dec 2026): Army Group 1 on its new front 191 read 35, 41, 59, 69, 71% over 3.8
    // days against the plan's resume of 70: rising, the wait was worth it. A stack whose supply
    // stands still between the hard hold and the resume level gets nothing more by waiting.
    let game = Game::new();
    game.unit("Mitte", |r| r["plan_executing"] = json!(true));
    let read = |pct: f64| {
        json!({"divisions": [
            {"id": "m1", "army": "Mitte", "province_id": 3488, "state_id": 6, "supply_percent": pct},
            {"id": "m2", "army": "Mitte", "province_id": 3488, "state_id": 6, "supply_percent": pct}]})
    };
    let roster = game.roster.borrow().clone();
    let plan = json!({"war": {"supply_floor": 50, "supply_hold": 35, "supply_resume": 70,
        "rest_max_days": 6, "relief_after_days": 30}});
    let op = json!({"id": "op_france"});
    let mut u = unit("Mitte".into(), Role::Line, &Value::Null, &Value::Null);
    u.enemy = "FRA".into();
    let at_war = vec!["FRA".to_string()];
    let pace = |state: &mut State, pct: f64, at: GameHour| {
        *game.supply.borrow_mut() = Some(read(pct));
        supply_pace(
            state,
            &game,
            &plan,
            "op_france",
            &op,
            &u,
            &roster,
            &at_war,
            "l",
            at,
        )
        .unwrap()
    };
    let mut state = State::default();
    assert!(matches!(pace(&mut state, 35.0, START), Paced::Acted(_)));
    for (day, pct) in [(1, 41.0), (2, 59.0), (3, 69.0)] {
        assert_eq!(
            pace(&mut state, pct, START + day * DAY),
            Paced::Held,
            "{pct}"
        );
    }
    assert_eq!(pace(&mut state, 71.0, START + 4 * DAY), Paced::Go);
    // standing still at 52 for a day: what the railways bring there; it goes on
    let mut flat = State::default();
    assert!(matches!(pace(&mut flat, 35.0, START), Paced::Acted(_)));
    assert_eq!(pace(&mut flat, 52.0, START + DAY), Paced::Held);
    assert_eq!(pace(&mut flat, 52.0, START + 2 * DAY), Paced::Go);
    let note = &flat.op_notes["op_france:supply:Mitte"];
    assert!(note.contains("a day without rising"), "{note}");
    // below the hard hold it waits however long the supply stands
    let mut low = State::default();
    assert!(matches!(pace(&mut low, 20.0, START), Paced::Acted(_)));
    assert_eq!(pace(&mut low, 30.0, START + DAY), Paced::Held);
    assert_eq!(pace(&mut low, 30.0, START + 2 * DAY), Paced::Held);
}

/// pr6b 1939.03.10 (state/1939.03.10.22.json, peace): Armee Süd (24) and Panzergruppe Ost (14)
/// both held state 67 by one area defence each; its five provinces 479 10/-5.3, 11467 8/-3.6,
/// 6512 8/-2.5, 9511 8/-1.6, 9457 6/-0.1. Armee Mitte stood in 64/66/68 with room, Armee Pommern
/// in 63 (9252 at -0.8 with two of its divisions: under one division's draw).
struct Stations {
    calls: RefCell<Vec<(String, Value)>>,
    /// the hoi4_supply reply
    supply: RefCell<Value>,
}
impl Tools for Stations {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_supply" => self.supply.borrow().clone(),
            "hoi4_states" => {
                // the game's centres (hoi4_states GER, b38g); 74 is own (Sudeten Silesia)
                let rows: Vec<Value> = [
                    (67, 3088.0, 1531.0),
                    (74, 3077.0, 1518.0),
                    (66, 3060.0, 1544.0),
                    (68, 3042.0, 1570.0),
                    (64, 3005.0, 1567.0),
                    (63, 3056.0, 1595.0),
                    (65, 3014.0, 1544.0),
                ]
                .iter()
                .map(|(id, x, z)| json!({"state_id": id, "x": x, "z": z, "owner": "GER", "controller": "GER"}))
                .collect();
                json!({"states": rows})
            }
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

fn pr6b_roster() -> Value {
    let area = json!([{"kind": "area_defense", "id": 1, "states": []}]);
    json!({"armies": [
        {"army": "Armee Süd", "division_count": 24, "commander": "List", "states": {"67": 24},
         "main_state": 67, "plan": area, "battle_plan_orders": 1},
        {"army": "Panzergruppe Ost", "division_count": 14, "commander": "Guderian",
         "states": {"67": 14}, "main_state": 67, "plan": area, "battle_plan_orders": 1},
        {"army": "Armee Mitte", "division_count": 24, "commander": "Kluge",
         "states": {"64": 16, "66": 6, "68": 2}, "main_state": 64, "plan": area, "battle_plan_orders": 1},
        {"army": "Armee Pommern", "division_count": 24, "commander": "Manstein",
         "states": {"63": 24}, "main_state": 63, "plan": area, "battle_plan_orders": 1}]})
}

/// The pr6b 1939.03.10 supply read: (province, state, supply, headroom, [(army, divisions)]).
/// (province, state, supply, headroom, [(army, divisions)])
type ProvinceRow<'a> = (i64, i64, f64, f64, &'a [(&'a str, usize)]);

fn pr6b_supply(heads: &[ProvinceRow]) -> Value {
    let mut divs = Vec::new();
    let mut provs = Vec::new();
    for (p, st, sup, h, who) in heads {
        provs.push(json!({"province_id": p, "state_id": st, "supply": sup, "demand": sup - h, "headroom": h}));
        for (army, n) in who.iter() {
            for i in 0..*n {
                divs.push(
                    json!({"id": format!("{army}-{p}-{i}"), "army": army, "province_id": p,
                    "state_id": st, "supply_need": 1.27}),
                );
            }
        }
    }
    json!({"supply_available": true, "divisions": divs, "provinces": provs})
}

const SUED: &str = "Armee Süd";
const PZO: &str = "Panzergruppe Ost";
const MITTE: &str = "Armee Mitte";
const POMM: &str = "Armee Pommern";

fn pr6b_0310() -> Value {
    pr6b_supply(&[
        (479, 67, 7.311, -5.347, &[(SUED, 5), (PZO, 3)]),
        (6512, 67, 8.869, -2.479, &[(SUED, 5), (PZO, 3)]),
        (9511, 67, 8.869, -1.581, &[(SUED, 5), (PZO, 3)]),
        (11467, 67, 7.701, -3.551, &[(SUED, 5), (PZO, 3)]),
        (9457, 67, 8.869, -0.123, &[(SUED, 4), (PZO, 2)]),
        (375, 64, 21.994, 21.146, &[(MITTE, 1)]),
        (478, 64, 20.39, 19.542, &[(MITTE, 1)]),
        (3367, 64, 17.292, 16.445, &[(MITTE, 1)]),
        (552, 66, 10.876, 10.311, &[(MITTE, 1)]),
        (3283, 66, 7.231, 6.666, &[(MITTE, 1)]),
        (444, 68, 11.935, 11.456, &[(MITTE, 1)]),
        (9252, 63, 2.52, -0.815, &[(POMM, 2)]),
        (6282, 63, 14.819, 11.483, &[(POMM, 3)]),
    ])
}

fn feed_call(state: &mut State, tools: &Stations, wars: &Value, now: GameHour) -> Option<String> {
    let plan = json!({"war": {"me": "GER"}});
    stations(state, tools, &plan, &pr6b_roster(), wars, &[], "l", now).unwrap()
}

fn peace() -> Value {
    json!({"wars": {"validated": true, "enemies": []}})
}

fn widened(tools: &Stations) -> Vec<(String, Value)> {
    tools
        .calls
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_area_defense")
        .map(|(_, a)| (text(&a["army"]).to_string(), a["states"].clone()))
        .collect()
}

fn station_armies(read: &Value, roster: &Value) -> Vec<StationArmy> {
    list(roster, "armies")
        .iter()
        .map(|r| {
            let name = text(&r["army"]).to_string();
            let v: Vec<f64> = list(read, "divisions")
                .iter()
                .filter(|d| text(&d["army"]) == name)
                .filter_map(|d| d["supply_need"].as_f64())
                .collect();
            StationArmy {
                divisions: r["division_count"].as_u64().unwrap_or(0) as usize,
                need: v.iter().sum::<f64>() / v.len().max(1) as f64,
                prefer: area_states(r),
                name,
            }
        })
        .collect()
}

fn read_rooms(read: &Value) -> HashMap<i64, StateRoom> {
    let all: Vec<String> = list(read, "divisions")
        .iter()
        .map(|d| text(&d["army"]).to_string())
        .collect();
    station_rooms(read, &all)
}

fn pr6b_centres() -> HashMap<i32, (f64, f64)> {
    [
        (67, 3088.0, 1531.0),
        (74, 3077.0, 1518.0),
        (66, 3060.0, 1544.0),
        (68, 3042.0, 1570.0),
        (64, 3005.0, 1567.0),
        (63, 3056.0, 1595.0),
        (65, 3014.0, 1544.0),
    ]
    .iter()
    .map(|(s, x, z)| (*s, (*x, *z)))
    .collect()
}

#[test]
fn pr6b_two_armies_holding_one_state_are_solved_apart() {
    // pr6b 1939.03.10: Armee Süd (24) and Panzergruppe Ost (14) both held state 67 (five
    // provinces at -0.1..-5.3); the solve keeps 67 for one of them and gives the other read room
    let read = pr6b_0310();
    let solved = solve_stations(
        &station_armies(&read, &pr6b_roster()),
        &read_rooms(&read),
        &pr6b_centres(),
        5,
    );
    assert_eq!(solved[SUED].0, vec![67]);
    assert!(!solved[PZO].0.contains(&67), "{:?}", solved[PZO]);
    assert_eq!(solved[PZO].0[0], 66, "the nearest state no army holds");
    // no state carries more than its read supply
    let need = 1.27;
    let rooms = read_rooms(&read);
    for (s, r) in &rooms {
        let holders = solved.values().filter(|(v, _)| v.contains(s)).count();
        assert!(
            holders <= 1 || r.low * r.provinces as f64 >= need * 14.0,
            "state {s} shared"
        );
    }
}

/// pr8b 1939.06.15 (state/1939.06.15.08.json `stacking.provinces`: supply, headroom and the
/// division count per province): 11467, state 67's hub, at -3.0 with 8 divisions of 4 armies
/// (measured by measure275: Panzergruppe Ost 5, Pommern, Süd and Nord 1 each); every army's one
/// area order held the shared core states. The split by army outside 11467 follows the
/// armies' states (the snapshot keeps counts only).
fn pr8b_0615() -> Value {
    const NORD: &str = "Armee Nord";
    pr6b_supply(&[
        (
            11467,
            67,
            7.825,
            -3.001,
            &[(PZO, 5), (POMM, 1), (SUED, 1), (NORD, 1)],
        ),
        (
            9511,
            67,
            8.994,
            3.069,
            &[(PZO, 3), (SUED, 1), (POMM, 1), (NORD, 1)],
        ),
        (
            479,
            67,
            7.313,
            0.468,
            &[(PZO, 2), (SUED, 1), (POMM, 1), (NORD, 1)],
        ),
        (6512, 67, 9.213, 0.897, &[(SUED, 2), (POMM, 1), (NORD, 1)]),
        (9457, 67, 11.953, 1.771, &[(SUED, 2), (POMM, 1), (NORD, 1)]),
        (6282, 63, 14.478, 11.092, &[(POMM, 3)]),
        (6309, 63, 8.701, 5.315, &[(POMM, 3)]),
        (9252, 63, 2.607, -0.779, &[(POMM, 3)]),
        (9361, 63, 7.264, 3.878, &[(POMM, 3)]),
        (552, 66, 10.879, 6.889, &[(SUED, 4)]),
        (3283, 66, 7.233, 3.243, &[(SUED, 4)]),
        (9570, 66, 8.979, 4.988, &[(SUED, 4)]),
        (3438, 66, 11.004, 8.052, &[(SUED, 3)]),
        (6521, 64, 21.718, 18.047, &[(NORD, 4)]),
        (375, 64, 24.331, 23.438, &[(NORD, 1)]),
        (3473, 68, 16.316, 13.794, &[(NORD, 3)]),
        (444, 68, 11.938, 11.109, &[(NORD, 1)]),
        (3258, 62, 18.52, 17.062, &[(NORD, 3)]),
    ])
}

fn pr8b_roster() -> Value {
    let area = |s: &[i64]| json!([{"kind": "area_defense", "id": 1, "states": s}]);
    json!({"armies": [
        {"army": SUED, "division_count": 24, "commander": "List", "states": {"66": 15, "67": 7},
         "plan": area(&[67, 66, 53, 52, 62, 63, 64, 68]), "battle_plan_orders": 1},
        {"army": POMM, "division_count": 24, "commander": "Manstein", "states": {"63": 12, "67": 5},
         "plan": area(&[63, 67, 62, 64, 66, 68, 53, 52]), "battle_plan_orders": 1},
        {"army": "Armee Nord", "division_count": 18, "commander": "Bock", "states": {"64": 5, "67": 5},
         "plan": area(&[64, 67, 68, 62, 63, 66]), "battle_plan_orders": 1},
        {"army": PZO, "division_count": 14, "commander": "Guderian", "states": {"67": 10},
         "plan": area(&[67]), "battle_plan_orders": 1}]})
}

fn moves(tools: &Stations) -> Vec<(String, String, Value)> {
    tools
        .calls
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_area_defense" || n == "hoi4_army_plan")
        .map(|(n, a)| (n.clone(), text(&a["army"]).to_string(), a["states"].clone()))
        .collect()
}

#[test]
fn pr8b_four_armies_meeting_in_11467_are_stationed_apart_by_whole_moves() {
    let read = pr8b_0615();
    let provinces = province_supply(&read).unwrap();
    let stationed: Vec<String> = [SUED, POMM, "Armee Nord", PZO]
        .iter()
        .map(|s| s.to_string())
        .collect();
    // 11467 is short 3.0 (two divisions' draw) and holds four armies; 9511 holds 6, over the
    // stack limit; 9252's -0.8 is one army's, under one division's draw: noise
    assert_eq!(
        station_trouble(&read, &provinces, &stationed),
        vec![9511, 11467]
    );
    let solved = solve_stations(
        &station_armies(&read, &pr8b_roster()),
        &read_rooms(&read),
        &pr6b_centres(),
        5,
    );
    // one assignment: the troubled state 67 is one army's; a state is shared only where the
    // supply left carried the whole rest of the second army
    let holders_67: Vec<&String> = solved
        .iter()
        .filter(|(_, (v, _))| v.contains(&67))
        .map(|(a, _)| a)
        .collect();
    assert_eq!(holders_67, vec![&SUED.to_string()], "{solved:?}");
    assert_eq!(solved[POMM].0[0], 63);
    assert_eq!(solved[SUED].0[0], 67);
    assert!(!solved[PZO].0.contains(&67));
    // the step: armies move whole (clear, then one area order over the solved states), one a
    // call, each at most once in its walk; no one-state widening
    let tools = Stations {
        calls: RefCell::new(Vec::new()),
        supply: RefCell::new(read.clone()),
    };
    let mut state = State::default();
    let plan = json!({"war": {"me": "GER"}});
    let mut lines = Vec::new();
    for _ in 0..6 {
        if let Some(l) = stations(
            &mut state,
            &tools,
            &plan,
            &pr8b_roster(),
            &peace(),
            &[],
            "l",
            START,
        )
        .unwrap()
        {
            lines.push(l);
        }
    }
    let m = moves(&tools);
    assert!(
        lines[0].contains("Panzergruppe Ost's station [67] has 8 division(s)"),
        "{lines:?}"
    );
    assert_eq!(m[0].0, "hoi4_army_plan");
    assert_eq!(
        m[1],
        (
            "hoi4_army_area_defense".into(),
            PZO.into(),
            json!(solved[PZO].0)
        )
    );
    let mut per: HashMap<&str, usize> = HashMap::new();
    for (tool, army, _) in &m {
        if tool == "hoi4_army_area_defense" {
            *per.entry(army.as_str()).or_default() += 1;
        }
    }
    assert!(per.values().all(|n| *n == 1), "{m:?}");
    // once the stations read fed nothing moves again (no re-solve without a clear change)
    let before = moves(&tools).len();
    *tools.supply.borrow_mut() = pr6b_supply(&[
        (11467, 67, 7.825, 1.2, &[(SUED, 4)]),
        (552, 66, 10.879, 2.0, &[(PZO, 5)]),
        (9252, 63, 2.607, -0.5, &[(POMM, 2)]),
    ]);
    for d in [DAY, 8 * DAY, 30 * DAY] {
        assert_eq!(
            stations(
                &mut state,
                &tools,
                &plan,
                &pr8b_roster(),
                &peace(),
                &[],
                "l",
                START + d
            )
            .unwrap(),
            None
        );
    }
    assert_eq!(moves(&tools).len(), before);
}

#[test]
fn stationing_by_supply_leaves_war_operations_and_unread_supply_alone() {
    let tools = Stations {
        calls: RefCell::new(Vec::new()),
        supply: RefCell::new(pr6b_0310()),
    };
    // at war the stations no operation owns (and in contact with no enemy) are still cured
    // (round 6); the unordered armies' first stations stay a peace step
    let war = json!({"wars": {"validated": true, "enemies": ["POL"]}});
    assert!(feed_call(&mut State::default(), &tools, &war, START).is_some());
    tools.calls.borrow_mut().clear();
    // an army an operation owns is its operation's (Armee Süd: not moved, its draw is taken off
    // each of 67's provinces, which leaves none a division's room): Panzergruppe Ost leaves 67
    let mut state = State::default();
    state.op_owned.insert(SUED.into(), "op".into());
    let line = feed_call(&mut state, &tools, &peace(), START).unwrap();
    assert!(
        line.starts_with("operation station: Panzergruppe Ost's station [67]"),
        "{line}"
    );
    let m = moves(&tools);
    assert!(m.iter().all(|(_, a, _)| a == PZO), "{m:?}");
    assert!(!m.last().unwrap().2.as_array().unwrap().contains(&json!(67)));
    tools.calls.borrow_mut().clear();
    // a read the game was rebuilding (pr6b 1939.03.03: every province at 0.0) moves nothing
    *tools.supply.borrow_mut() = pr6b_supply(&[
        (479, 67, 0.0, -11.4, &[(SUED, 5), (PZO, 2)]),
        (6282, 63, 0.0, -3.3, &[(POMM, 2)]),
    ]);
    assert_eq!(
        feed_call(&mut State::default(), &tools, &peace(), START),
        None
    );
    assert!(widened(&tools).is_empty());
}

/// pr9b 1938.10.02 (state/1938.10.02.11.json): 479, state 67's hub, at -1.4 with Armee Süd's 4
/// and the two returned Legion divisions (no station of theirs); state 67 as a whole had room,
/// so the per-state solve of round 5 left Süd's station [67] "solved" from 1938.09 to 1939.01.
fn pr9b_1002() -> Value {
    const LC: &str = "Legion Condor";
    const LC2: &str = "Legion Condor II";
    let rows: &[ProvinceRow] = &[
        (479, 67, 5.115, -1.426, &[(LC, 1), (LC2, 1), (SUED, 4)]),
        (6512, 67, 6.364, 1.879, &[(SUED, 4)]),
        (9511, 67, 6.673, 2.188, &[(SUED, 4)]),
        (11467, 67, 5.505, 1.019, &[(SUED, 4)]),
        (9457, 67, 6.364, 3.0, &[(SUED, 3)]),
        (552, 66, 7.235, 5.264, &[(MITTE, 2)]),
        (3283, 66, 5.035, 3.065, &[(MITTE, 2)]),
        (3438, 66, 6.002, 4.031, &[(MITTE, 2)]),
        (3485, 66, 5.115, 3.144, &[(MITTE, 2)]),
        (3510, 66, 3.742, 1.77, &[(MITTE, 2)]),
        (3545, 66, 4.081, 2.109, &[(MITTE, 2)]),
        (6462, 66, 6.673, 4.702, &[(MITTE, 2)]),
        (6534, 66, 6.251, 4.281, &[(MITTE, 2)]),
        (6595, 66, 9.488, 7.517, &[(MITTE, 2)]),
        (9470, 66, 5.759, 3.001, &[(MITTE, 2)]),
        (3473, 68, 11.718, 6.382, &[(PZO, 2)]),
        (444, 68, 6.725, 6.402, &[(PZO, 1)]),
        (6282, 63, 10.765, 8.724, &[(POMM, 2)]),
        (6309, 63, 5.404, 3.363, &[(POMM, 2)]),
        (6334, 63, 6.887, 4.846, &[(POMM, 2)]),
        (11372, 63, 4.13, 2.089, &[(POMM, 2)]),
    ];
    let mut v = pr6b_supply(rows);
    // the read's own draw: 479's six divisions demand 6.541 (1.09 each)
    for d in v["divisions"].as_array_mut().unwrap() {
        d["supply_need"] = json!(1.09);
    }
    v
}

fn pr9b_roster() -> Value {
    let area = |s: &[i64]| json!([{"kind": "area_defense", "id": 1, "states": s}]);
    json!({"armies": [
        {"army": SUED, "division_count": 19, "commander": "List", "states": {"67": 19},
         "plan": area(&[67]), "battle_plan_orders": 1},
        {"army": MITTE, "division_count": 20, "commander": "Kluge", "states": {"66": 20},
         "plan": area(&[66]), "battle_plan_orders": 1},
        {"army": PZO, "division_count": 3, "commander": "Guderian", "states": {"68": 3},
         "plan": area(&[68]), "battle_plan_orders": 1},
        {"army": POMM, "division_count": 8, "commander": "Manstein", "states": {"63": 8},
         "plan": area(&[63]), "battle_plan_orders": 1},
        {"army": "Legion Condor", "division_count": 1, "commander": null, "states": {"67": 1},
         "plan": [], "battle_plan_orders": 0},
        {"army": "Legion Condor II", "division_count": 1, "commander": null, "states": {"67": 1},
         "plan": [], "battle_plan_orders": 0}]})
}

#[test]
fn pr9b_a_stack_the_station_did_not_make_is_cured_by_the_same_solve() {
    let read = pr9b_1002();
    let provinces = province_supply(&read).unwrap();
    let stationed: Vec<String> = [SUED, MITTE, PZO, POMM]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(station_trouble(&read, &provinces, &stationed), vec![479]);
    // 479's supply left after the Legions (5.115 - 2.18) bounds state 67: 13 of Süd's 19
    let rooms = station_rooms(&read, &stationed);
    assert!((rooms[&67].low - 2.935).abs() < 1e-9, "{:?}", rooms[&67]);
    let tools = Stations {
        calls: RefCell::new(Vec::new()),
        supply: RefCell::new(read),
    };
    let mut state = State::default();
    let plan = json!({"war": {"me": "GER"}});
    let line = stations(
        &mut state,
        &tools,
        &plan,
        &pr9b_roster(),
        &peace(),
        &[],
        "l",
        START,
    )
    .unwrap()
    .expect("Süd's station spreads");
    assert!(
        line.contains("Armee Süd's station [67] has 4 division(s)"),
        "{line}"
    );
    // one area order that adds states (no clear): Süd keeps 67 and spreads into a second state
    let m = moves(&tools);
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(m[0].0, "hoi4_army_area_defense");
    let to = m[0].2.as_array().unwrap();
    assert!(to.contains(&json!(67)) && to.len() >= 2, "{to:?}");
    // at war (or in the build-up) the cure still runs for the stations no operation owns; an
    // army an operation owns is left to it
    let tools = Stations {
        calls: RefCell::new(Vec::new()),
        supply: RefCell::new(pr9b_1002()),
    };
    let war = json!({"wars": {"validated": true, "enemies": ["POL"]}});
    let mut state = State::default();
    assert!(stations(
        &mut state,
        &tools,
        &plan,
        &pr9b_roster(),
        &war,
        &[],
        "l",
        START
    )
    .unwrap()
    .is_some());
    let mut state = State::default();
    state.op_owned.insert(SUED.into(), "op_poland".into());
    tools.calls.borrow_mut().clear();
    let _ = stations(
        &mut state,
        &tools,
        &plan,
        &pr9b_roster(),
        &war,
        &[],
        "l",
        START,
    )
    .unwrap();
    assert!(moves(&tools).iter().all(|(_, a, _)| a != SUED));
}

/// pr7b 1939.03.26: after the March annexation 14 provinces read supply 0.0 for one read (9511 at
/// -4.3), fed in the reads before and after: a partial rebuild of the supply map. The read is
/// skipped; a province still at 0.0 at the next read is real.
#[test]
fn a_read_with_a_fed_province_at_zero_is_a_supply_rebuild_and_moves_nothing() {
    let fed = pr6b_supply(&[
        (9511, 67, 8.9, 1.0, &[(SUED, 5)]),
        (479, 67, 7.3, 0.5, &[(SUED, 5)]),
    ]);
    let rebuild = pr6b_supply(&[
        (9511, 67, 0.0, -4.3, &[(SUED, 5)]),
        (479, 67, 7.3, -0.5, &[(SUED, 5)]),
    ]);
    let mut state = State::default();
    assert!(settled_supply(&mut state, &fed).is_some());
    assert!(
        settled_supply(&mut state, &rebuild).is_none(),
        "partial rebuild"
    );
    // the same 0.0 again: real now
    assert!(settled_supply(&mut state, &rebuild).is_some());
    // the station step on the rebuild read: no order
    let tools = Stations {
        calls: RefCell::new(Vec::new()),
        supply: RefCell::new(fed),
    };
    let mut state = State::default();
    assert_eq!(feed_call(&mut state, &tools, &peace(), START), None);
    *tools.supply.borrow_mut() = rebuild;
    assert_eq!(
        feed_call(&mut state, &tools, &peace(), START + 2 * DAY),
        None
    );
    assert!(widened(&tools).is_empty());
}

/// pr8b 1939.09.01-09.16: Armee Pommern, Mitte and Süd stand partly in states Germany does not
/// control; every area defence over them is refused 'invalid_arguments: state 71 is not controlled
/// by the player'.
struct NotControlled {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for NotControlled {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        match name {
            "hoi4_armies" => Ok(json!({"armies": [
                {"army": "Armee Pommern", "division_count": 18, "commander": "Kesselring",
                 "states": {"63": 6, "71": 3, "66": 2}, "main_state": 63},
                {"army": "Armee Mitte", "division_count": 20, "commander": "Kluge",
                 "states": {"66": 8, "70": 4}, "main_state": 66},
                {"army": "Armee Süd", "division_count": 19, "commander": "List",
                 "states": {"71": 5, "68": 5}, "main_state": 68}]})),
            "hoi4_army_area_defense" => Err(crate::error::Error::new(
                "invalid_arguments",
                "state 71 is not controlled by the player: an area order covers own states",
            )),
            _ => Ok(json!({"receipt": {"status": "Verified"}})),
        }
    }
}

#[test]
fn pr8b_a_refused_order_never_holds_the_declaration_and_the_hold_is_bounded() {
    let tools = NotControlled {
        calls: RefCell::new(Vec::new()),
    };
    let plan = json!({});
    let mut state = State::default();
    // the declaration's tick: the three refused orders hold nothing (pr8b: each tick ended
    // 'the declaration waits for its armies' orders' and the war never started)
    let (sent, idle) = order_before_declaration(&mut state, &tools, &plan, "l", START).unwrap();
    assert!(sent.is_none(), "{sent:?}");
    assert_eq!(idle.len(), 3);
    assert_eq!(
        tools
            .calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_army_area_defense")
            .count(),
        3
    );
    // past PRE_HOLD from the first pass no order is tried before this declaration
    let before = tools.calls.borrow().len();
    let (sent, _) =
        order_before_declaration(&mut state, &tools, &plan, "l", START + PRE_HOLD + 1).unwrap();
    assert!(sent.is_none());
    assert!(tools.calls.borrow()[before..]
        .iter()
        .all(|(n, _)| n != "hoi4_army_area_defense"));
}

/// The same armies, with the player's controlled states readable (hoi4_states owned_only).
struct Controlled {
    calls: RefCell<Vec<(String, Value)>>,
}
impl Tools for Controlled {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        match name {
            "hoi4_states" => Ok(json!({"states": [
                {"state_id": 63, "owner": "GER", "controller": "GER"},
                {"state_id": 66, "owner": "GER", "controller": "GER"},
                {"state_id": 68, "owner": "GER", "controller": "GER"}]})),
            _ => NotControlled {
                calls: RefCell::new(Vec::new()),
            }
            .call(name, args)
            .or_else(|_| Ok(json!({"receipt": {"status": "Verified"}}))),
        }
    }
}

#[test]
fn pr8b_the_area_defence_covers_only_states_the_player_controls() {
    let tools = Controlled {
        calls: RefCell::new(Vec::new()),
    };
    let plan = json!({"war": {"me": "GER"}});
    let mut state = State::default();
    let (sent, _) = order_before_declaration(&mut state, &tools, &plan, "l", START).unwrap();
    assert!(sent.is_some());
    let calls = tools.calls.borrow();
    let (_, args) = calls
        .iter()
        .find(|(n, _)| n == "hoi4_army_area_defense")
        .unwrap();
    assert_eq!(args["army"], "Armee Pommern");
    assert_eq!(args["states"], json!([63, 66]), "state 71 is not ours");
}

#[test]
fn a_declaration_no_longer_due_clears_its_hold_for_the_next_war() {
    let mut state = State::default();
    state.done.insert(PREDECL_FIRST.into(), START);
    state
        .done
        .insert("predecl:Armee Pommern".into(), IDLE_HOLD_TRIES);
    // still due: the bounded hold stays
    predecl_settle(&mut state, true);
    assert!(state.done.contains_key(PREDECL_FIRST));
    // no declaration due any more (sent, or never sent): a later war starts a fresh hold
    predecl_settle(&mut state, false);
    assert!(!state.done.contains_key(PREDECL_FIRST));
    assert!(!state.done.contains_key("predecl:Armee Pommern"));
}

// THE DECISIVE OBJECTIVE (seat 293, after pr193c, c287a and w189a)

/// pr193c's France on 1940.06.09 as a small graph: we stand in Champagne 18 (3560); Picardy
/// 785 and Paris 16 lie open beyond it, Centre 24 behind Paris; Alsace 28 has a fort on every
/// way in (549, 11502: bunker 10 in the 1.20.1 history) and Brittany 14 is not in the read.
fn decisive_france_graph() -> HashMap<i64, ground::Prov> {
    let fort = |p: i64, borders: &[(i64, f64)]| {
        let mut r = graph_row(p, 28, "hills", borders);
        r["forts_in_history"] = json!([{"building": "bunker", "level": 10.0}]);
        r
    };
    ground::read_graph(&json!({"provinces": [
        graph_row(3560, 18, "plains", &[(549, -0.6), (11606, 0.0), (3447, 0.0)]),
        graph_row(3447, 785, "plains", &[(3560, 0.0), (11606, 0.0)]),
        graph_row(11606, 16, "plains", &[(3560, 0.0), (3447, 0.0), (512, 0.0)]),
        graph_row(512, 24, "plains", &[(11606, 0.0)]),
        fort(549, &[(3560, -0.6), (11502, 0.0)]),
        fort(11502, &[(549, 0.0), (9575, 0.0)]),
        graph_row(9575, 42, "plains", &[(11502, 0.0)])]}))
}

fn france_land() -> HashSet<i64> {
    [16, 28, 785, 24, 14, 17].into_iter().collect()
}

#[test]
fn alsace_is_behind_forts_while_lorraine_is_french_and_open_from_behind_once_it_is_ours() {
    // 1.20.1 map (scripts/hoi4facts/mapgraph.py): Alsace 28's provinces and their borders out of
    // the state; bunker 10 on all but 1346 (mountain), which borders only Lorraine 17
    let fort = |p: i64, borders: &[(i64, f64)]| {
        let mut r = graph_row(p, 28, "hills", borders);
        r["forts_in_history"] = json!([{"building": "bunker", "level": 10.0}]);
        r
    };
    let g = ground::read_graph(&json!({"provinces": [
        fort(549, &[(563, 0.0), (3530, 0.0), (1346, 0.0)]),
        fort(3629, &[(11516, 0.0), (11531, 0.0)]),
        fort(9559, &[(5291, 0.0), (9575, 0.0), (11516, 0.0)]),
        graph_row(1346, 28, "mountain", &[(521, 0.0), (11516, 0.0), (549, 0.0)]),
        graph_row(563, 42, "plains", &[(549, 0.0)]),
        graph_row(11531, 42, "plains", &[(3629, 0.0)]),
        graph_row(9575, 42, "plains", &[(9559, 0.0)]),
        graph_row(3530, 978, "plains", &[(549, 0.0)]),
        graph_row(5291, 18, "hills", &[(9559, 0.0)]),
        graph_row(521, 17, "plains", &[(1346, 0.0)]),
        graph_row(11516, 17, "forest", &[(1346, 0.0), (3629, 0.0), (9559, 0.0)])]}));
    assert!(fortified_states(&g, &france_land()).contains(&28));
    let lorraine_ours: HashSet<i64> = [16, 28, 785, 24, 14].into_iter().collect();
    assert!(!fortified_states(&g, &lorraine_ours).contains(&28));
}

#[test]
fn pr193c_france_at_half_its_surrender_paris_is_decisive_and_the_maginot_is_left_alone() {
    let g = decisive_france_graph();
    let fortified = fortified_states(&g, &france_land());
    assert!(fortified.contains(&28), "{fortified:?}");
    assert!(!fortified.contains(&18) && !fortified.contains(&16) && !fortified.contains(&42));
    let allowed = |_: i64| true;
    let infrastructure = |_: i64| None;
    let enemy = |_: i64| 0.0;
    let gr = ground::Ground {
        g: &g,
        allowed: &allowed,
        infrastructure: &infrastructure,
        enemy: &enemy,
    };
    let costs = ground::state_costs(&gr, &[3560], &ground::INFANTRY);
    // pr193c 06.09: progress 0.497 with Pas de Calais 29 (308) and Champagne 18 (122) held
    let need = decisive_need(430.0, 4578.0, Some(0.497), 0.3);
    assert!((need - 435.2).abs() < 1.0, "{need}");
    // worth from the 1.20.1 state files: 1 a province + 10 a victory point
    let rows = vec![
        (16, 509.0),
        (28, 208.0),
        (785, 55.0),
        (24, 259.0),
        (14, 270.0),
    ];
    let (set, off) = decisive_pick(&rows, &costs, &fortified, need);
    assert_eq!(set.first(), Some(&16), "Paris first: {set:?} {costs:?}");
    assert!(!set.contains(&28), "{set:?}");
    assert!(off.contains(&28), "the Maginot is left alone: {off:?}");
    assert!(off.contains(&14), "no way read to Brittany: {off:?}");
    assert!(
        !off.contains(&785),
        "Picardy, on the way, stays open: {off:?}"
    );
    assert!(!off.contains(&16));
}

#[test]
fn at_the_declaration_the_decisive_set_covers_the_limit_share_and_still_leaves_the_forts() {
    let g = decisive_france_graph();
    let fortified = fortified_states(&g, &france_land());
    let allowed = |_: i64| true;
    let infrastructure = |_: i64| None;
    let enemy = |_: i64| 0.0;
    let gr = ground::Ground {
        g: &g,
        allowed: &allowed,
        infrastructure: &infrastructure,
        enemy: &enemy,
    };
    let costs = ground::state_costs(&gr, &[3560], &ground::INFANTRY);
    // nothing held, no progress read: the plan's limit share of all the worth
    let need = decisive_need(0.0, 2000.0, None, 0.3);
    assert!((need - 600.0).abs() < 1e-9);
    let rows = vec![(16, 509.0), (28, 208.0), (785, 55.0), (24, 259.0)];
    let (set, off) = decisive_pick(&rows, &costs, &fortified, need);
    assert!(set.contains(&16) && set.contains(&24), "{set:?}");
    assert!(off.contains(&28) && !set.contains(&28), "{set:?} {off:?}");
}

#[test]
fn a_country_behind_forts_everywhere_is_still_attacked_where_it_must_be() {
    // only fortified states: the open ones cannot cover the need, so the forts enter the set
    let g = decisive_france_graph();
    let fortified = fortified_states(&g, &france_land());
    let mut costs = HashMap::new();
    costs.insert(28, 5.0);
    let (set, off) = decisive_pick(&[(28, 208.0)], &costs, &fortified, 100.0);
    assert_eq!(set, vec![28]);
    assert!(off.is_empty());
}

#[test]
fn with_no_ground_read_the_decisive_objective_restricts_nothing() {
    let (set, off) = decisive_pick(
        &[(16, 509.0), (28, 208.0)],
        &HashMap::new(),
        &HashSet::new(),
        100.0,
    );
    assert!(set.is_empty() && off.is_empty());
}

#[test]
fn a_line_aimed_only_at_left_alone_states_turns_to_the_decisive_state() {
    // pr193c 06.02: Panzergruppe Ost's arrow [28, 18] (plan_state spearfor 28) and the stuck
    // point at 549; with 28 left alone its line keeps 18, and a line of [28] alone turns to Paris
    let mut state = State::default();
    state.done.insert("op:op_france:decisive:0".into(), 16);
    state.done.insert("op:op_france:decisiveoff:28".into(), 1);
    let u = Unit {
        name: "Panzergruppe Ost".into(),
        role: Role::Mobile,
        members: vec![],
        enemy: "FRA".into(),
        own_states: vec![],
        click: None,
        line: vec![28, 18],
        anchor: None,
        spear: true,
        side: None,
        own_enemy: false,
        ring: false,
        path: vec![],
        enemies: vec![],
    };
    let roster = json!({"armies": []});
    assert_eq!(
        decisive_trim(&mut state, &roster, "op_france", &u, vec![28, 18]),
        vec![18]
    );
    assert_eq!(
        decisive_trim(&mut state, &roster, "op_france", &u, vec![28]),
        vec![16]
    );
    assert_eq!(
        decisive_trim(&mut state, &roster, "op_france", &u, vec![16, 785]),
        vec![16, 785]
    );
    assert!(decisive_off(&state, "op_france", 28));
    assert!(!decisive_off(&state, "op_france", 785));
}

#[test]
fn pr193c_the_worn_line_gives_its_worn_divisions_for_the_fresh_of_the_idle_army() {
    // pr193c 06.16: Army Group 1 rests, its fighting divisions at organisation 19 of the rested
    // 41; Army 2 (fresh, 46) idle on a hold at home. Balanced share 0.7 -> worn under 28.7,
    // careful 0.85 -> fresh from 34.85 (illustrative defines; the live ones are read)
    let read = json!({"divisions": [
        {"id": "m1", "army": "Armee Mitte", "organisation": 12.0},
        {"id": "m2", "army": "Armee Mitte", "organisation": 19.0},
        {"id": "m3", "army": "Armee Mitte", "organisation": 40.0},
        {"id": "n1", "army": "Armee Nord", "organisation": 25.0},
        {"id": "r1", "army": "Army 2", "organisation": 46.0},
        {"id": "r2", "army": "Army 2", "organisation": 45.0},
        {"id": "r3", "army": "Army 2", "organisation": 46.06},
        {"id": "t1", "army": "Army 3", "organisation": 30.0}]});
    let members = vec!["Armee Mitte".to_string(), "Armee Nord".to_string()];
    let idle = vec!["Army 2".to_string(), "Army 3".to_string()];
    let (m, worn, r, fresh) =
        rotation_pick(&read, &members, &idle, 0.7 * 41.0, 0.85 * 41.0).unwrap();
    assert_eq!(m, "Armee Mitte");
    assert_eq!(worn, vec!["m1", "m2"]);
    assert_eq!(r, "Army 2");
    assert_eq!(fresh, vec!["r3", "r1"]);
    // no fresh division anywhere: no rotation
    assert!(rotation_pick(
        &read,
        &members,
        &["Army 3".to_string()],
        0.7 * 41.0,
        0.85 * 41.0
    )
    .is_none());
}

#[test]
fn pr193c_the_armour_s_bare_front_gives_its_divisions_to_the_arrowed_one() {
    // pr193c 06.02: Panzergruppe Ost front 150 (3 divisions, offensive into [28, 18]) and front
    // 151 (5, no offensive)
    let fronts = vec![
        json!({"kind": "front", "id": 150, "divisions": 3, "offensives": [{"id": 193}]}),
        json!({"kind": "front", "id": 151, "divisions": 5, "offensives": []}),
    ];
    let read = json!({"divisions": [
        {"id": "p1", "army": "Panzergruppe Ost", "province_id": 10, "heading_province": null},
        {"id": "p2", "army": "Panzergruppe Ost", "province_id": 20, "heading_province": null},
        {"id": "p3", "army": "Panzergruppe Ost", "province_id": 21, "heading_province": null},
        {"id": "p4", "army": "Panzergruppe Ost", "province_id": 21, "heading_province": 10}]});
    let root_of: HashMap<i64, i64> = [(10, 150), (20, 151), (21, 151)].into_iter().collect();
    let ours: HashSet<String> = ["p1", "p2", "p3", "p4"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        spear_one_axis(&fronts, &read, &root_of, &ours),
        Some((150, vec!["p2".to_string(), "p3".to_string()]))
    );
    // both fronts arrowed (or none): nothing to move
    let both = vec![
        fronts[0].clone(),
        json!({"id": 151, "offensives": [{"id": 9}]}),
    ];
    assert_eq!(spear_one_axis(&both, &read, &root_of, &ours), None);
}

// builder 283c, pr9b (5 Dec 2026): op_poland primed 09.01.14, its declaration due 09.03.07, held
// by "planning 0.26 against 0.27 wanted" to 09.06.16 for a bonus no plan named a wait for
#[test]
fn pr9b_a_planning_bonus_short_by_a_hundredth_never_holds_the_declaration_past_its_date() {
    let units = vec![unit(
        "Armee Nord".into(),
        Role::Line,
        &Value::Null,
        &Value::Null,
    )];
    let roster = json!({"armies": [{"army": "Armee Nord", "division_count": 24, "planning": {"mean": 0.26}}]});
    let op = json!({"planning_gate": true});
    // before the date the bonus is still built
    let mut state = State::default();
    assert!(planning_held(&mut state, "op_poland", &op, &units, &roster, START).is_some());
    // in the declaration's own pass (the pre-declaration burst) it holds nothing
    state.done.insert("preexec".into(), START + DAY);
    assert!(planning_held(&mut state, "op_poland", &op, &units, &roster, START + DAY).is_none());
    // the declaration due and waiting: nothing held either
    let mut state = State::default();
    planning_held(&mut state, "op_poland", &op, &units, &roster, START);
    mark_due(&mut state, "op_poland", START + DAY);
    assert!(planning_held(&mut state, "op_poland", &op, &units, &roster, START + DAY).is_none());
}

// pr9b: Panzergruppe Ost's attack was refused in the declaration's burst (09.06.16), then waited
// "to commence its attack for organisation 20 of 27" until 09.17 and executed on 09.20
#[test]
fn pr9b_the_opening_blows_armour_commences_at_once_not_after_a_rest() {
    let game = Game::new();
    game.unit("Mitte", |r| r["planning"] = json!({"mean": 0.05}));
    *game.supply.borrow_mut() = Some(mitte_orgs([20.0, 20.0, 20.0, 20.0]));
    let tools = WithDefines(&game);
    let plan = json!({"war": {"rest_max_days": 20}});
    let op = json!({"id": "op_poland"});
    let mut pz = unit(
        "Panzergruppe Ost".into(),
        Role::Strike,
        &Value::Null,
        &Value::Null,
    );
    pz.enemy = "POL".into();
    let roster = game.roster.borrow().clone();
    let declared = START + 5 * DAY;
    let mut state = State::default();
    state.done.insert("op:op_poland:primed".into(), START);
    state.done.insert("op:op_poland:war0:POL".into(), declared);
    assert!(commence_wait(
        &mut state,
        &tools,
        &plan,
        "op_poland",
        &op,
        &pz,
        &roster,
        declared + 3
    )
    .is_none());
    // a phase after the opening (the operation executed once) waits as before
    state.done.insert("op:op_poland:exec".into(), declared + 6);
    state.done.remove("op:op_poland:commenced:Mitte");
    let _ = commence_wait(
        &mut state,
        &tools,
        &plan,
        "op_poland",
        &op,
        &pz,
        &roster,
        declared + DAY,
    );
    // an operation first prepared at war (primed after it met the war) is no opening blow
    let mut late = State::default();
    late.done.insert("op:op_poland:war0:POL".into(), declared);
    late.done
        .insert("op:op_poland:primed".into(), declared + DAY);
    assert!(!opening_blow(&late, "op_poland", "POL"));
    assert!(opening_blow(
        &{
            let mut s = State::default();
            s.done.insert("op:op_poland:primed".into(), START);
            s.done.insert("op:op_poland:war0:POL".into(), declared);
            s
        },
        "op_poland",
        "POL"
    ));
}

// pr9b: states 36 -> 40 by 09.13, then flat; the per-day line names it
#[test]
fn pr9b_the_opening_writes_one_line_a_day_with_executed_armour_and_states_taken() {
    let mut pz = unit(
        "Panzergruppe Ost".into(),
        Role::Strike,
        &Value::Null,
        &Value::Null,
    );
    pz.enemy = "POL".into();
    let mut nord = unit("Armee Nord".into(), Role::Wing, &Value::Null, &Value::Null);
    nord.enemy = "POL".into();
    let roster = json!({"armies": [
        {"army": "Panzergruppe Ost", "plan_executing": false,
         "plan": [{"offensives": [{"target": {"states": [87, 10]}, "executing": false}]}]},
        {"army": "Armee Nord", "plan_executing": true,
         "plan": [{"offensives": [{"target": {"states": [97]}, "executing": true}]}]}
    ]});
    let wars = json!({"wars": {"wars": [{"enemy": {"tag": "POL"}, "enemy_land": {"states_owned": 22, "states_controlled": 18}}]}});
    let units = vec![pz, nord];
    let mut state = State::default();
    state.done.insert("op:op_poland:war0:POL".into(), START);
    state.done.insert("op:op_poland:primed".into(), START - DAY);
    let line = opening_day(
        &mut state,
        "op_poland",
        &units,
        &roster,
        &wars,
        "POL",
        START + 7 * DAY + 3,
    )
    .expect("the day's line");
    assert!(
        line.starts_with("opening POL: day 8, executed 1 of 2,"),
        "{line}"
    );
    assert!(
        line.contains("Panzergruppe Ost [10, 87] NOT executing"),
        "{line}"
    );
    assert!(line.contains("states taken 4 of 22"), "{line}");
    // once a day
    assert!(opening_day(
        &mut state,
        "op_poland",
        &units,
        &roster,
        &wars,
        "POL",
        START + 7 * DAY + 9
    )
    .is_none());
    assert!(opening_day(
        &mut state,
        "op_poland",
        &units,
        &roster,
        &wars,
        "POL",
        START + 8 * DAY
    )
    .is_some());
}

// builder 283c, pr9b 1939.07-08 (seat 281's measure): Panzergruppe Ost marched whole into state
// 67, whose tightest province had room for under 3 divisions; the march spreads by room now
#[test]
fn pr9b_the_armours_march_spreads_over_its_start_states_by_the_tightest_province() {
    let read = json!({
        "provinces": [
            {"state_id": 67, "province_id": 479, "supply": 4.935},
            {"state_id": 67, "province_id": 480, "supply": 6.0},
            {"state_id": 67, "province_id": 481, "supply": 7.0},
            {"state_id": 66, "province_id": 470, "supply": 6.0},
            {"state_id": 66, "province_id": 471, "supply": 9.0},
            {"state_id": 68, "province_id": 490, "supply": 9.0}
        ],
        "divisions": [
            {"army": "Armee Süd", "province_id": 479, "supply_need": 1.0},
            {"army": "Armee Süd", "province_id": 479, "supply_need": 1.0},
            {"army": "Panzergruppe Ost", "province_id": 900, "supply_need": 1.0},
            {"army": "Panzergruppe Ost", "province_id": 900, "supply_need": 1.0}
        ]
    });
    // 67: 2.935 left in 479 a province, 3 provinces -> 8; 66: 5 a province (the stack), 2 -> 10
    assert_eq!(
        march_states(&read, "Panzergruppe Ost", &[67, 66, 68], 14),
        vec![67, 66]
    );
    // few enough for the first state: it alone
    assert_eq!(
        march_states(&read, "Panzergruppe Ost", &[67, 66, 68], 8),
        vec![67]
    );
    // nothing read: the first state as before
    assert_eq!(
        march_states(&Value::Null, "Panzergruppe Ost", &[67, 66], 14),
        vec![67]
    );
}

// s1pol (10.11-10.12): the layout carved Armee Rhein out of Armee Mitte, the next day op_lowlands'
// assembly moved 12 divisions into Mitte and 1 out: one destination per army within CLAIM_HOLD
#[test]
fn s1pol_an_army_the_layout_carved_is_not_pulled_by_an_assembly_the_same_days() {
    let mut state = State::default();
    claim_army(&mut state, "Armee Mitte", "layout", START);
    assert_eq!(
        claimed_elsewhere(
            &state,
            &["Panzergruppe Ost", "Armee Mitte"],
            "op_lowlands",
            START + DAY
        ),
        Some("layout".to_string())
    );
    // its own owner goes on; another army is free
    assert!(claimed_elsewhere(&state, &["Armee Mitte"], "layout", START + DAY).is_none());
    assert!(claimed_elsewhere(&state, &["Army 2"], "op_lowlands", START + DAY).is_none());
    // after CLAIM_HOLD the army is free again, and old claims are dropped
    assert!(
        claimed_elsewhere(&state, &["Armee Mitte"], "op_lowlands", START + CLAIM_HOLD).is_none()
    );
    claim_army(&mut state, "Army 2", "op_lowlands", START + CLAIM_HOLD);
    assert!(!state
        .done
        .keys()
        .any(|k| k.starts_with("claim:Armee Mitte")));
}

// builder 283c, s2aw (1940.04.09): the pre-declaration burst of Denmark's and Norway's declaration
// executed op_france (execute_on at_war_with:HOL, HOL never at war) and op_lowlands; 9915 German
// losses against 95 French in 14 days. The burst is for the declarations due now only.
#[test]
fn s2aw_a_declarations_burst_executes_only_the_operations_of_that_war() {
    let france = json!({"id": "op_france", "enemies": ["FRA", "LUX", "BEL"], "execute_on": "at_war_with:HOL"});
    let lowlands =
        json!({"id": "op_lowlands", "enemies": ["BEL", "HOL"], "execute_on": "at_war_with:HOL"});
    let denmark =
        json!({"id": "op_weser_den", "enemies": ["DEN"], "execute_on": "at_war_with:DEN"});
    let now = 60_796_756;
    let mut state = State::default();
    state.done.insert("preexec".into(), now);
    // no target recorded: every operation, as before
    assert!(pre_executing_op(&state, &france, now));
    state.done.insert(format!("{PRE_FOR}DEN"), now);
    state.done.insert(format!("{PRE_FOR}NOR"), now);
    assert!(pre_executing_op(&state, &denmark, now));
    assert!(!pre_executing_op(&state, &france, now));
    assert!(!pre_executing_op(&state, &lowlands, now));
    // the burst over, nothing
    assert!(!pre_executing_op(&state, &denmark, now + PRE_EXECUTE + 1));
}

// builder 283c, p10a (cut10): the date's tick (09.02.10) spent its turn on 'Armee West Nord has no
// order before the declaration'; Poland went on 09.02.14. The orders go out ahead of the date,
// outside the PRE_HOLD bound, and leave the date's own hold fresh.
#[test]
fn p10a_the_armies_get_their_orders_ahead_of_the_declarations_date() {
    let tools = Unordered {
        calls: RefCell::new(Vec::new()),
    };
    let plan = json!({});
    let mut state = State::default();
    // days ahead of the date, long past any PRE_HOLD of an earlier pass
    state.done.insert(PREDECL_FIRST.into(), START - 3 * DAY);
    let line = order_ahead_of_declaration(&mut state, &tools, &plan, "l", START)
        .unwrap()
        .expect("an order ahead of the date");
    assert!(line.contains("Armee West Süd has no order"), "{line}");
    assert!(tools
        .calls
        .borrow()
        .iter()
        .any(|(n, a)| n == "hoi4_army_area_defense" && a["army"] == "Armee West Süd"));
    // the date's own bound is not started by the orders ahead
    assert_eq!(state.done.get(PREDECL_FIRST), Some(&(START - 3 * DAY)));
    // a declaration near keeps the tries (no retry of a refused order every tick)
    predecl_settle(&mut state, true);
    assert_eq!(state.done.get("predecl:Armee West Süd"), Some(&1));
}

// builder 283c, cut9w8 (op_france executes on HOL's hour; France at war since 1939): the opening
// blow counts from the newest war of any of the operation's enemies, so an attacker facing France
// commences at once too
#[test]
fn w10f_an_operation_whose_old_enemy_is_long_at_war_still_opens_at_once_on_the_new_war() {
    let mut state = State::default();
    state.done.insert("op:op_france:war0:FRA".into(), START);
    state
        .done
        .insert("op:op_france:primed".into(), START + 100 * DAY);
    assert!(!opening_blow(&state, "op_france", "FRA"));
    state
        .done
        .insert("op:op_france:war0:BEL".into(), START + 200 * DAY);
    assert!(opening_blow(&state, "op_france", "FRA"));
    state
        .done
        .insert("op:op_france:exec".into(), START + 200 * DAY);
    assert!(!opening_blow(&state, "op_france", "FRA"));
}

#[test]
fn w10f_the_attack_executes_first_once_execute_on_holds_while_another_enemy_is_at_war() {
    // w10f (5 Dec 2026): op_france (enemies FRA, LUX, BEL; execute_on at_war_with:HOL) was at war
    // with FRA since 1939, so the pass before a declaration never applied; from HOL's declaration
    // each pass ended at a prepare order (stacking, 'supply before the attack: railway toward
    // province 3488 (state 980 ...)') and Army Group 3 executed 41 days later
    let game = Game::new();
    let mut plan = plan();
    plan["operations"][0]["execute_on"] = json!("at_war_with:HOL");
    let mut state = State::default();
    prepared(&mut state, &game, &plan);
    *game.enemies.borrow_mut() = vec!["POL"];
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.op_notes["op_pol"].contains("waits for execute_on"));
    // the start line starves: the prepare has a railway to ask for
    let ids = |n: usize| -> Vec<Value> { (0..n).map(|i| json!(format!("a{i}"))).collect() };
    let divisions: Vec<Value> = (0..26)
        .map(|i| json!({"id": format!("a{i}"), "army": "Mitte"}))
        .collect();
    *game.supply.borrow_mut() = Some(json!({"divisions": divisions,
        "supply_nodes": [{"node": 1, "kind": "hub", "province_id": 3500, "railway_level": 0}],
        "provinces": [
        {"province_id": 3488, "state_id": 67, "divisions": 26, "division_ids": ids(26),
         "supply": 1.66, "demand": 21.3, "railway_level": 0,
         "flows": [{"node": 1, "flow": 1.4, "node_province": 3500}]}]}));
    game.calls.borrow_mut().clear();
    *game.enemies.borrow_mut() = vec!["POL", "HOL"];
    burst(&mut state, &game, &plan, START + 2 * DAY);
    let sent = game.orders();
    let first_exec = sent
        .iter()
        .position(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(true))
        .expect("an execute");
    let first_prep = sent
        .iter()
        .position(|(n, _)| n == "hoi4_railway_build" || n == "hoi4_army_detach");
    assert!(
        first_prep.is_none_or(|p| p > first_exec),
        "{:?}",
        sent.iter()
            .map(|(n, a)| format!("{n} {}", text(&a["army"])))
            .collect::<Vec<_>>()
    );
    assert_eq!(first_exec, 0, "{sent:?}");
}

// builder 283c, c11w (cut11, 6 Dec 2026): op_france printed 'opening FRA: day 229' every day (France
// at war since 1939, before the prepare), and the orders ahead gave grouped, owned armies area
// defences their operation cleared again in the declaration's burst
#[test]
fn c11w_no_opening_line_for_an_old_war_and_no_order_ahead_for_a_grouped_army() {
    let units: Vec<Unit> = Vec::new();
    let roster = json!({"armies": []});
    let wars = json!({});
    let mut state = State::default();
    state.done.insert("op:op_france:war0:FRA".into(), START);
    state
        .done
        .insert("op:op_france:primed".into(), START + 60 * DAY);
    assert!(opening_day(
        &mut state,
        "op_france",
        &units,
        &roster,
        &wars,
        "FRA",
        START + 229 * DAY
    )
    .is_none());
    state
        .done
        .insert("op:op_france:war0:BEL".into(), START + 228 * DAY);
    assert!(opening_day(
        &mut state,
        "op_france",
        &units,
        &roster,
        &wars,
        "BEL",
        START + 229 * DAY
    )
    .is_some());
    // ahead: an army an operation owns gets no area defence (Unordered: Armee West Süd has a general)
    let tools = Unordered {
        calls: RefCell::new(Vec::new()),
    };
    let mut state = State::default();
    state
        .op_owned
        .insert("Armee West Süd".into(), "op_france".into());
    let _ = order_ahead_of_declaration(&mut state, &tools, &json!({}), "l", START).unwrap();
    assert!(!tools
        .calls
        .borrow()
        .iter()
        .any(|(n, a)| n == "hoi4_army_area_defense" && a["army"] == "Armee West Süd"));
}

/// c11n: Armee Pommern stands in Army Group 2 (op_lowlands' group, no front drawn yet), a general,
/// no order of its own.
struct GroupedIdle;
impl Tools for GroupedIdle {
    fn call(&self, name: &str, _args: &Value) -> Result<Value> {
        Ok(match name {
            "hoi4_armies" => json!({"armies": [
                {"army": "Armee Pommern", "division_count": 12, "commander": "Bock",
                 "army_group": "Army Group 2", "states": {"51": 6, "56": 6}, "main_state": 51},
                {"army": "Army Group 2", "division_count": 0}]}),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn c11n_an_army_of_an_operations_group_gets_no_area_defence_at_the_declaration() {
    let mut state = State::default();
    state
        .op_owned
        .insert("Army Group 2".into(), "op_lowlands".into());
    let (sent, idle) =
        order_before_declaration(&mut state, &GroupedIdle, &json!({}), "l", START).unwrap();
    assert!(sent.is_none(), "{sent:?}");
    assert_eq!(idle, vec!["Armee Pommern"]);
    // a group no operation owns: the army still gets its hold
    let mut free = State::default();
    let (sent, _) =
        order_before_declaration(&mut free, &GroupedIdle, &json!({}), "l", START).unwrap();
    assert!(sent.is_some());
}

#[test]
fn c11n_an_enemy_across_a_strait_that_has_not_capitulated_is_not_out() {
    // c11n (6 Dec 2026): Denmark lost Jutland, Sonderjylland and Fyn, kept Zealand (Copenhagen,
    // VP 20) across the Great Belt: no land border, `no_land_front` lists it, the game's flag
    // reads false; op_weser_den called it "enemy out of the war", cleared Army 7 and Denmark stood
    let mut state = State::default();
    let fought = json!({"wars": {"enemies": ["DEN"], "no_land_front": []},
        "borders": [{"neighbour_tag": "DEN", "own_border_states": [909], "neighbour_states": [912]}]});
    assert!(!left_the_land(&mut state, "op_weser_den", &fought, "DEN"));
    let islands = json!({"wars": {"enemies": ["DEN"], "no_land_front": ["DEN"],
            "wars": [{"enemy": {"tag": "DEN"}, "enemy_capitulated": false}],
            "wars_won": [], "fighting": ["DEN"]},
        "borders": []});
    assert!(!left_the_land(&mut state, "op_weser_den", &islands, "DEN"));
    assert!(!really_out(&islands, "DEN"));
    // an unread flag is no capitulation either
    let unread = json!({"wars": {"enemies": ["DEN"], "no_land_front": ["DEN"]}, "borders": []});
    assert!(!left_the_land(&mut state, "op_weser_den", &unread, "DEN"));
    // the game's own flag, or no state left, makes it out
    let fell = json!({"wars": {"enemies": ["DEN"], "no_land_front": ["DEN"],
            "wars": [{"enemy": {"tag": "DEN"}, "enemy_capitulated": true}]},
        "borders": []});
    assert!(left_the_land(&mut state, "op_weser_den", &fell, "DEN"));
    let landless = json!({"wars": {"enemies": ["DEN"], "no_land_front": ["DEN"],
            "wars_won": ["DEN"]}, "borders": []});
    assert!(left_the_land(&mut state, "op_weser_den", &landless, "DEN"));
}

#[test]
fn c11w_a_worn_group_never_stops_its_whole_arrow_while_the_armour_carries() {
    // c11w (6 Dec 2026): Army Group 3 stopped its arrow to rest 06.16-06.24, 06.28-07.09 and
    // 07.12-07.14 ('rested 7.2 days', 'rested 11.6 days') while Panzergruppe Ost carried alone
    let game = Game::new();
    for a in ["Mitte", "Nord"] {
        game.unit(a, |r| {
            r["plan_executing"] = json!(true);
            r["planning"] = json!({"mean": 0.12});
        });
    }
    game.unit("Mitte", |r| r["army_group"] = json!("Army Group 3"));
    let tools = WithDefines(&game);
    let plan = json!({});
    let op = json!({"id": "op_x"});
    let mut grp = unit(
        "Army Group 3".into(),
        Role::Group,
        &Value::Null,
        &Value::Null,
    );
    grp.enemy = "FRA".into();
    let mut armour = unit("Nord".into(), Role::Mobile, &Value::Null, &Value::Null);
    armour.enemy = "FRA".into();
    let units = vec![grp.clone(), armour];
    let at_war = vec!["FRA".to_string()];
    let mut state = State::default();
    let roster = game.roster.borrow().clone();
    let pace = |state: &mut State, now: GameHour| {
        ready_pace(
            state, &tools, &plan, "op_x", &op, &grp, &units, &roster, &at_war, "l", now,
        )
        .unwrap()
    };
    *game.supply.borrow_mut() = Some(mitte_orgs([68.0, 70.0, 70.0, 72.0]));
    *game.battles.borrow_mut() = Some(mitte_battles(0, 0));
    assert_eq!(pace(&mut state, START), Paced::Go);
    // worn and losing 6 of 9 while the armour carries: a wing would rest; the group attacks on
    *game.supply.borrow_mut() = Some(mitte_orgs([35.0, 38.0, 60.0, 65.0]));
    *game.battles.borrow_mut() = Some(mitte_battles(9, 6));
    assert_eq!(pace(&mut state, START + DAY), Paced::Go);
    assert!(!game
        .orders()
        .iter()
        .any(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(false)));
    assert!(!state.done.contains_key("op:op_x:readyheld:Army Group 3"));
    // named exhausted: the mode rule keeps its worn divisions out (balanced)
    assert!(
        state.done.contains_key("op:op_x:exhausted:Army Group 3"),
        "{:?} {:?}",
        state.done,
        state.op_notes
    );
    assert!(
        state.op_notes["op_x:ready:Army Group 3"].contains("a group never stops its whole arrow"),
        "{}",
        state.op_notes["op_x:ready:Army Group 3"]
    );
}

/// c11n (6 Dec 2026): op_weser_nor drew land fronts against Norway, 'no_border', 05.16-05.30.
/// No land border with the enemy: no front; an unread borders list says nothing.
#[test]
fn no_land_front_against_a_country_with_no_land_border() {
    let wars = json!({"borders": [
        {"neighbour_tag": "DEN", "hostile": true, "own_border_states": [58], "neighbour_states": [99]},
        {"neighbour_tag": "SWI", "hostile": false, "own_border_states": [1], "neighbour_states": [2]}]});
    assert!(no_land_border(&wars, "NOR"));
    assert!(!no_land_border(&wars, "DEN"));
    assert!(!no_land_border(&json!({}), "NOR"));
    assert!(!no_land_border(&json!({"borders": []}), "NOR"));
    assert!(!no_land_border(&wars, ""));
}

#[test]
fn t299p_a_border_front_whose_enemy_capitulated_attacks_the_next_enemy_from_where_it_stands() {
    // c11w/t299p (6 Dec 2026): Belgium fell on 06.07; Army Group 3's front 164 already spanned the
    // new French border, held 41 divisions, had no offensive and did not execute to 07.16
    let game = Game::new();
    two_fronts(&game, 30, 38);
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(420, 42, "plains", &[(60, 0.0)]),
        graph_row(60, 6, "forest", &[(420, 0.0), (61, 0.0)]),
        graph_row(61, 6, "plains", &[(60, 0.0), (900, 0.0)])]}));
    let mut grp = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "HOL", "enemies": ["HOL", "BEL"], "own_states": [57, 56, 42]}),
        &json!({"target_line": [7]}),
    );
    grp.members = vec!["Mitte".into()];
    let units = vec![grp];
    let op = json!({"id": "op", "enemies": ["HOL", "BEL", "FRA"]});
    let mut state = State::default();
    state.done.insert(key("op", "by_command"), 1);
    state.done.insert(key("op", "deep_line"), 1);
    state.done.insert(key("op", "spread:Army Group 1:2"), START);
    state
        .done
        .insert(key("op", "bfront:Army Group 1:110"), START);
    state.done.insert(key("op", "out:BEL"), START);
    state.done.insert(key("op", "out:HOL"), START);
    // Belgium is out; France borders the front's state 42
    let wars = json!({"wars": {"enemies": ["FRA"]}, "borders": [
        {"neighbour_tag": "FRA", "neighbour_states": [6], "own_border_states": [42]}]});
    let roster = game.roster.borrow().clone();
    state.skip(START, "opexec", "Army Group 1", DAY);
    let line = border_fronts(
        &mut state, &game, "op", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("the turn on France");
    assert!(line.contains("against FRA from its front 110"), "{line}");
    assert!(
        state.op_notes["op:bturn:Army Group 1:110"].contains("its standing front 110 turns on FRA")
    );
    let off = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_offensive")
        .unwrap();
    assert_eq!(off.1["parent_order"], json!(110));
    // the execute follows in the war's next call
    assert!(!state.skipped(START, "opexec", "Army Group 1"));
}

#[test]
fn c13w_a_stretch_facing_only_states_left_alone_takes_no_room_in_the_spread() {
    // c13w (6 Dec 2026, 07.09): 58 of the groups' 139 divisions stood fresh in the Saar and the
    // Rhineland facing only the Maginot 28, which the decisive objective leaves alone
    let game = Game::new();
    capacity_theatre(&game, 0, 68);
    let wars = json!({"wars": {"enemies": ["HOL", "BEL"]}, "borders": [
        {"neighbour_tag": "HOL", "neighbour_states": [7], "own_border_states": [57]},
        {"neighbour_tag": "BEL", "neighbour_states": [6], "own_border_states": [42]}]});
    let mut grp = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "HOL", "enemies": ["HOL", "BEL"], "own_states": [57, 42]}),
        &json!({"target_line": [7]}),
    );
    grp.members = vec!["Mitte".into(), "Sued".into()];
    let units = vec![grp];
    let op = json!({"id": "op", "enemies": ["HOL", "BEL"], "refine_days": 0});
    let mut state = State::default();
    state.done.insert(key("op", "by_command"), 1);
    state.done.insert(key("op", "deep_line"), 1);
    // the forest state 6 is left alone by the decisive objective
    state.done.insert(key("op", "decisiveoff:6"), START);
    let roster = game.roster.borrow().clone();
    let line = border_fronts(
        &mut state, &game, "op", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("a spread");
    assert!(line.contains("by capacity"), "{line}");
    let spread = game
        .orders()
        .into_iter()
        .find(|(n, a)| n == "hoi4_army_plan" && a["distribute"].is_object())
        .expect("a spread by weights");
    assert_eq!(
        spread.1["distribute"]["weights"],
        json!({"109": 10, "110": 0})
    );
    assert!(state.op_notes["op:capacity_off:Army Group 1"].contains("no room facing [6]"));
}

#[test]
fn c13w2_a_front_without_an_attack_beside_one_that_has_it_gets_its_own_offensive() {
    // c13w2 (6 Dec 2026): Army Group 3's front 202 held 35-37 divisions with no offensive from
    // 06.09 to 06.21 beside front 163's offensive 167; France stood at 0.0
    let game = Game::new();
    game.unit("Army Group 1", |r| {
        r["plan"] = json!([
            {"kind": "front", "id": 109, "executing": true, "divisions": 10,
             "line": {"states": [57]}, "offensives": [{"id": 111, "divisions": 10}]},
            {"kind": "front", "id": 110, "executing": true, "divisions": 35,
             "line": {"states": [42]}, "offensives": []}]);
    });
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(420, 42, "plains", &[(60, 0.0)]),
        graph_row(60, 6, "forest", &[(420, 0.0), (61, 0.0)]),
        graph_row(61, 6, "plains", &[(60, 0.0), (900, 0.0)])]}));
    let mut grp = unit(
        "Army Group 1".into(),
        Role::Group,
        &json!({"enemy": "FRA", "own_states": [57, 42]}),
        &json!({"target_line": [7]}),
    );
    grp.members = vec!["Mitte".into()];
    let units = vec![grp];
    let op = json!({"id": "op", "enemies": ["FRA"]});
    let wars = json!({"wars": {"enemies": ["FRA"]}, "borders": [
        {"neighbour_tag": "FRA", "neighbour_states": [6, 7], "own_border_states": [42, 57]}]});
    let mut state = State::default();
    state.done.insert(key("op", "by_command"), 1);
    state.done.insert(key("op", "deep_line"), 1);
    state.done.insert(key("op", "spread:Army Group 1:2"), START);
    let roster = game.roster.borrow().clone();
    // before the operation's attack executed: nothing drawn
    let mut early = State::default();
    early.done.insert(key("op", "by_command"), 1);
    early.done.insert(key("op", "deep_line"), 1);
    early.done.insert(key("op", "spread:Army Group 1:2"), START);
    early.skip(START, "opspread", "Army Group 1", DAY);
    early.skip(START, "opcap", "Army Group 1", DAY);
    assert!(
        border_fronts(&mut early, &game, "op", &op, &units, &roster, &wars, "l", START)
            .unwrap()
            .is_none()
    );
    state.done.insert(key("op", "exec"), START);
    state.skip(START, "opspread", "Army Group 1", DAY);
    state.skip(START, "opcap", "Army Group 1", DAY);
    let line = border_fronts(
        &mut state, &game, "op", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("front 110's own offensive");
    assert!(line.contains("against FRA from its front 110"), "{line}");
}

struct TwoIdle {
    calls: RefCell<Vec<(String, Value)>>,
}

impl Tools for TwoIdle {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        Ok(match name {
            "hoi4_armies" => json!({"armies": [
                {"army": "Armee West Nord", "division_count": 20, "commander": "Leeb",
                 "states": {"56": 8, "66": 6}, "main_state": 56},
                {"army": "Army 1", "division_count": 8, "commander": "Kluge",
                 "states": {"66": 8}, "main_state": 66}]}),
            _ => json!({"receipt": {"status": "Verified"}}),
        })
    }
}

#[test]
fn c15p_every_armys_order_goes_in_the_declarations_own_tick() {
    // c15p (cut15): 09.01.01 sent Armee West Nord's area defence and ended the tick; Poland was
    // declared 11 game hours later. Both idle armies get their order in one call, none is left
    let tools = TwoIdle {
        calls: RefCell::new(Vec::new()),
    };
    let mut state = State::default();
    let (sent, idle) =
        orders_before_declaration(&mut state, &tools, &json!({}), "l", START).unwrap();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent[0].contains(": Armee West Nord has no order"),
        "{sent:?}"
    );
    assert!(sent[1].contains(": Army 1 has no order"), "{sent:?}");
    assert!(idle.is_empty(), "{idle:?}");
    let sends = tools
        .calls
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_area_defense")
        .count();
    assert_eq!(sends, 2);
    // the same tick again sends nothing more (each army once per hour)
    let (again, _) = orders_before_declaration(&mut state, &tools, &json!({}), "l", START).unwrap();
    assert!(again.is_empty(), "{again:?}");
}

/// Coordinator 9, 03:11 (l0, l0b, l1l2, w19a: offensives went to "Army Group 2"): an order the
/// server refuses `army_group_not_army` goes to each army the refusal names, by the same tool.
#[test]
fn an_order_refused_for_an_army_group_goes_to_the_groups_armies() {
    struct Groups(RefCell<Vec<(String, Value)>>);
    impl Tools for Groups {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            if name == "hoi4_army_offensive" && args["army"] == json!("Group A") {
                return Err(
                    crate::error::Error::new("army_group_not_army", "an army group")
                        .with_data(json!({"army_group": "Group A", "armies": ["One", "Two"]})),
                );
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Groups(RefCell::new(Vec::new()));
    let mut state = State::default();
    let line = order(
        &mut state,
        &tools,
        "lease",
        "op_x",
        "offensive of Group A",
        "hoi4_army_offensive",
        json!({"army": "Group A", "state_id": 7}),
    )
    .unwrap();
    let sent: Vec<String> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_offensive")
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert_eq!(sent, ["Group A", "One", "Two"], "{line}");
    assert!(line.contains("to the group's armies"), "{line}");
}

/// Coordinator 9 (03:42): an operation addresses a group's armies directly for a tool that
/// takes one army; the call the server refuses for a group is never sent.
#[test]
fn an_order_for_an_army_group_goes_to_its_armies_once_the_server_refused_it() {
    struct Groups(RefCell<Vec<(String, Value)>>);
    impl Tools for Groups {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            if name == "hoi4_armies" {
                return Ok(
                    json!({"army_groups": [{"army_group": "Group A"}], "armies": [
                    {"army": "One", "army_group": "Group A", "division_count": 4},
                    {"army": "Two", "army_group": "Group A", "division_count": 3},
                    {"army": "Three", "army_group": null, "division_count": 3}]}),
                );
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("Group A") {
                return Err(
                    crate::error::Error::new("army_group_not_army", "an army group")
                        .with_data(json!({"army_group": "Group A", "armies": ["One", "Two"]})),
                );
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Groups(RefCell::new(Vec::new()));
    let mut state = State::default();
    let mut lines = Vec::new();
    for _ in 0..2 {
        lines.push(
            order(
                &mut state,
                &tools,
                "lease",
                "op_x",
                "offensive of Group A",
                "hoi4_army_offensive",
                json!({"army": "Group A", "state_id": 7}),
            )
            .unwrap(),
        );
    }
    let sent: Vec<String> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_offensive")
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    // the first refusal teaches it; the second order is never sent to the group
    assert_eq!(sent, ["Group A", "One", "Two", "One", "Two"], "{lines:?}");
}

/// F47 (bridge 61c3354c; live w21c: the per-army offensives NotApplied, the armies had no front
/// of their own once the group's offensive was refused): with the server's own refusal shapes
/// (answer_shapes), an army the group refusal names without a front gets its own front first,
/// then the offensive; an army refused `army_has_no_front` gets its front and the offensive
/// again.
#[test]
fn an_army_without_its_own_front_gets_one_before_its_offensive() {
    struct Server(RefCell<Vec<(String, Value)>>, RefCell<bool>);
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            let refusal = |n: &str| {
                let e = crate::answer_shapes::sample(n).unwrap()["error"].clone();
                let code: &'static str = Box::leak(text(&e["code"]).to_string().into_boxed_str());
                Err(crate::error::Error::new(code, text(&e["message"]))
                    .with_data(e["data"].clone()))
            };
            if name == "hoi4_army_offensive" && args["army"] == json!("Heeresgruppe Nord") {
                return refusal("hoi4_army_offensive.army_group_not_army");
            }
            // Armee Nord has a front of its own; once, the server says it has none
            if name == "hoi4_army_offensive"
                && args["army"] == json!("Armee Nord")
                && !*self.1.borrow()
            {
                *self.1.borrow_mut() = true;
                return refusal("hoi4_army_offensive.army_has_no_front");
            }
            if let Some(r) = border_reads(name) {
                return Ok(r);
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Server(RefCell::new(Vec::new()), RefCell::new(false));
    let mut state = State::default();
    let line = order(
        &mut state,
        &tools,
        "lease",
        "op_x",
        "offensive of Heeresgruppe Nord",
        "hoi4_army_offensive",
        json!({"army": "Heeresgruppe Nord", "state_id": 78}),
    )
    .unwrap();
    let sent: Vec<String> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_offensive" || n == "hoi4_army_front")
        .map(|(n, a)| {
            format!(
                "{} {}",
                n.trim_start_matches("hoi4_army_"),
                text(&a["army"])
            )
        })
        .collect();
    // (bridge 13597159: the refusal's front_states name 3. Armee's state across: 85 from 64)
    let third: Vec<Value> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("3. Armee"))
        .map(|(_, a)| a.clone())
        .collect();
    assert!(
        !third.is_empty()
            && third
                .iter()
                .all(|a| a["state_id"] == json!(85) && a["from_states"] == json!([64])),
        "{third:?}"
    );
    assert_eq!(
        sent,
        [
            "offensive Heeresgruppe Nord",
            "offensive Armee Nord",
            "front Armee Nord",
            "offensive Armee Nord",
            "front 3. Armee",
            "offensive 3. Armee"
        ],
        "{line}"
    );
}

/// The reads an army's own front is drawn from (F54): Armee Nord stands in 5 and 6, 3. Armee in
/// 7; hostile 78 borders 5 and 7, hostile 79 borders 6; 90 (the far target) borders none.
fn border_reads(name: &str) -> Option<Value> {
    match name {
        "hoi4_armies" => Some(json!({"armies": [
            {"army": "Armee Nord", "army_group": "Heeresgruppe Nord", "states": {"5": 4, "6": 2}, "division_count": 6},
            {"army": "3. Armee", "army_group": "Heeresgruppe Nord", "states": {"7": 3}, "division_count": 3}],
            "army_groups": [{"army_group": "Heeresgruppe Nord", "armies": ["Armee Nord", "3. Armee"]}]})),
        "hoi4_wars" => {
            Some(json!({"borders": [{"hostile": true, "neighbour_states": [78, 79, 90]}]}))
        }
        "hoi4_province_graph" => Some(json!({"provinces": [
            {"province": 50, "state_id": 5, "borders": [{"province": 780}]},
            {"province": 60, "state_id": 6, "borders": [{"province": 790}]},
            {"province": 70, "state_id": 7, "borders": [{"province": 781}]},
            {"province": 780, "state_id": 78, "borders": []},
            {"province": 781, "state_id": 78, "borders": []},
            {"province": 790, "state_id": 79, "borders": []},
            {"province": 900, "state_id": 90, "borders": []}]})),
        _ => None,
    }
}

/// F54 (w24a: every army's own front toward the operation's far target refused
/// army_cannot_reach, 42 refusal lines, no offensive): the army's own front goes onto the
/// hostile state across the border it stands on (from the own states touching it), the
/// offensive toward the target after it; a refused front is asked once, never again.
#[test]
fn an_armys_own_front_is_drawn_on_the_border_it_stands_on_and_asked_once() {
    struct Server(RefCell<Vec<(String, Value)>>);
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            if let Some(r) = border_reads(name) {
                return Ok(r);
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("Heeresgruppe Nord") {
                let e = crate::answer_shapes::sample("hoi4_army_offensive.army_group_not_army")
                    .unwrap()["error"]
                    .clone();
                let mut data = e["data"].clone();
                data["armies"] = json!(["Armee Nord", "3. Armee"]);
                data["army_fronts"] = json!([{"army": "Armee Nord", "fronts": []},
                    {"army": "3. Armee", "fronts": []}]);
                return Err(
                    crate::error::Error::new("army_group_not_army", "group").with_data(data)
                );
            }
            if name == "hoi4_army_front" && args["army"] == json!("3. Armee") {
                return Err(crate::error::Error::new("army_cannot_reach", "no"));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Server(RefCell::new(Vec::new()));
    let mut state = State::default();
    for _ in 0..2 {
        order(
            &mut state,
            &tools,
            "lease",
            "op_x",
            "offensive of Heeresgruppe Nord",
            "hoi4_army_offensive",
            json!({"army": "Heeresgruppe Nord", "state_id": 90}),
        )
        .unwrap();
    }
    let fronts: Vec<Value> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_front" && a.get("request_id").is_some())
        .map(|(_, a)| a.clone())
        .collect();
    let nord: Vec<&Value> = fronts
        .iter()
        .filter(|a| a["army"] == json!("Armee Nord"))
        .collect();
    let third = fronts
        .iter()
        .filter(|a| a["army"] == json!("3. Armee"))
        .count();
    assert!(
        nord.first()
            .is_some_and(|a| a["state_id"] == json!(78) && a["from_state"] == json!(5))
            && third == 1,
        "{fronts:?}"
    );
}

/// F57 (coordinator 9, 06:53; w26a, plan-op-1796878038-68 to 84: Armee Mitte's offensive was
/// refused army_has_no_front 13 times in about 60 s, its own front never went: the own-soil
/// guard refused an army-wide front while one of its divisions was out on a strike): the
/// army's own front goes for the divisions it has free (the one out left out), and after a
/// typed refusal the offensive is not sent again unchanged: three order steps send it at most
/// twice (once, and once after its front).
#[test]
fn an_armys_front_goes_for_its_free_divisions_and_a_refusal_is_not_met_twice_unchanged() {
    struct Server(RefCell<Vec<(String, Value)>>);
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            if name == "hoi4_supply" {
                return Ok(json!({"divisions": [
                    {"id": "m1", "army": "Armee Mitte", "province_id": 1, "state_id": 63},
                    {"id": "m2", "army": "Armee Mitte", "province_id": 1, "state_id": 63},
                    {"id": "m3", "army": "Armee Mitte", "province_id": 1, "state_id": 63}]}));
            }
            if let Some(r) = border_reads(name) {
                return Ok(r);
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("Army Group 2") {
                let e = crate::answer_shapes::sample("hoi4_army_offensive.army_group_not_army")
                    .unwrap()["error"]
                    .clone();
                let mut data = e["data"].clone();
                data["armies"] = json!(["Armee Mitte"]);
                data["army_fronts"] = json!([{"army": "Armee Mitte", "fronts": [{"id": 78}],
                    "front_states": [{"state_id": 90, "controller": "POL", "borders": 5}]}]);
                return Err(
                    crate::error::Error::new("army_group_not_army", "group").with_data(data)
                );
            }
            if name == "hoi4_army_offensive" && args.get("request_id").is_some() {
                return Err(crate::error::Error::new("army_has_no_front", "no front"));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Server(RefCell::new(Vec::new()));
    let mut state = State::default();
    state
        .oblige
        .detached
        .insert("m1".into(), ("Armee Mitte".into(), 61, vec![61], 0));
    for _ in 0..3 {
        order(
            &mut state,
            &tools,
            "lease",
            "op_x",
            "offensive of Army Group 2",
            "hoi4_army_offensive",
            json!({"army": "Army Group 2", "state_id": 90}),
        )
        .unwrap();
    }
    let sent = |tool: &str| -> Vec<Value> {
        tools
            .0
            .borrow()
            .iter()
            .filter(|(n, a)| {
                n == tool && a.get("request_id").is_some() && a["army"] == json!("Armee Mitte")
            })
            .map(|(_, a)| a.clone())
            .collect()
    };
    let fronts = sent("hoi4_army_front");
    let offensives = sent("hoi4_army_offensive").len();
    assert!(
        fronts.len() == 1
            && fronts[0]["divisions"] == json!(["m2", "m3"])
            && fronts[0]["state_id"] == json!(90)
            && offensives <= 2,
        "fronts {fronts:?}; offensives {offensives}"
    );
}

#[test]
fn an_operation_that_wants_the_sky_starts_only_under_it_or_past_its_bound() {
    // coordinator order, 11 Dec 2026: the plans state `air.superiority: true` per operation and
    // nothing read it; the start now waits while the enemy's fighters out-size ours there
    let game = Game::new();
    let mut plan = plan();
    let mut state = State::default();
    burst(&mut state, &game, &plan, START);
    assert!(
        state.done.contains_key(&key("op_pol", "ready")),
        "the base plan reads ready"
    );
    plan["operations"][0]["air"] =
        json!({"regions": [5], "superiority": true, "cas": false, "max_wait_days": 4});
    let game = Game::new();
    let mut state = State::default();
    state.military.air_seen.insert(5, (300.0, START));
    burst(&mut state, &game, &plan, START);
    assert!(!state.done.contains_key(&key("op_pol", "ready")));
    assert!(
        state.op_notes["op_pol:sky"].contains("the start waits"),
        "{:?}",
        state.op_notes
    );
    // our fighters hold the region by the ratio a day later: the start goes on
    state.military.air_seen.insert(5, (0.0, START + DAY));
    burst(&mut state, &game, &plan, START + DAY);
    assert!(state.done.contains_key(&key("op_pol", "ready")));
    assert!(!state.op_notes.contains_key("op_pol:sky"));
    // the plan's bound: a lost sky past max_wait_days from the date holds no longer
    let mut state = State::default();
    mark_due(&mut state, "op_pol", START);
    state.military.air_seen.insert(5, (300.0, START + 4 * DAY));
    burst(&mut state, &game, &plan, START + 4 * DAY);
    assert!(state.done.contains_key(&key("op_pol", "ready")));
    assert!(state.op_notes["op_pol:sky"].contains("the attack starts"));
}

/// The game with a pockets read (hoi4_pockets' answer shape, launch/macos/pockets.rs `answer`).
struct WithPockets<'a>(&'a Game, Value);
impl Tools for WithPockets<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "hoi4_pockets" {
            self.0
                .calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            return Ok(self.1.clone());
        }
        self.0.call(name, args)
    }
}

#[test]
fn a_pocket_the_map_shows_is_attacked_by_the_divisions_waiting_beside_it() {
    // READINESS F8/B11 (10 Dec 2026): operations had no reduce step and no executor file called
    // hoi4_pockets; J2c read 0 pockets, so this is the read's own answer shape on the shed bed:
    // 6583 (state 8) cut off, 14 divisions waiting in the reserve of a full battle beside it
    let game = Game::new();
    let reserve: Vec<Value> = (0..14)
        .map(|i| json!({"id": format!("r{i}"), "province": 11435, "width": 10.0}))
        .collect();
    let engaged: Vec<Value> = (0..7)
        .map(|i| json!({"id": format!("e{i}"), "province": 11436, "width": 10.0}))
        .collect();
    *game.battles.borrow_mut() = Some(json!({"list": [
        {"province": 3488, "state": 980, "hours": 30, "our_side": "attacker", "winning": "attacker",
         "width": {"attacker_max": 70.0, "attacker_engaged": 70.0, "full": true},
         "attacker": {"engaged": 7, "reserve": 14, "engaged_divisions": engaged,
                      "reserve_divisions": reserve},
         "defender": {"engaged": 2, "reserve": 0}}]}));
    let mut divs: Vec<Value> = (0..14)
        .map(|i| {
            json!({"id": format!("r{i}"), "army": "West", "template": "Inf", "province_id": 11435,
                        "organisation": 40.0 + i as f64})
        })
        .collect();
    divs.extend((0..7).map(|i| {
        json!({"id": format!("e{i}"), "army": "West", "template": "Inf",
                                      "province_id": 11436, "organisation": 30.0})
    }));
    *game.supply.borrow_mut() = Some(json!({"divisions": divs}));
    *game.graph.borrow_mut() = Some(json!({"provinces": [
        graph_row(3488, 980, "forest", &[(11435, 0.0), (11436, 0.0), (3500, 0.0)]),
        graph_row(3500, 980, "plains", &[(11435, 0.0), (3488, 0.0)]),
        graph_row(6583, 8, "forest", &[(11435, 0.0)]),
        graph_row(11435, 42, "forest", &[(3488, 0.0), (3500, 0.0), (6583, 0.0)]),
        graph_row(11436, 42, "plains", &[(3488, 0.0)])]}));
    let wars = json!({"wars": {"enemies": ["BEL"]}, "borders": [
        {"neighbour_tag": "BEL", "own_border_states": [42], "neighbour_states": [980]}]});
    let units = vec![unit("West".into(), Role::Wing, &Value::Null, &Value::Null)];
    let roster = game.roster.borrow().clone();
    let read = json!({"enemy_side": ["BEL"], "supplied_areas": 1, "pockets": [
        {"provinces": 1, "province_ids": [6583], "states": [8], "touches_port": false}]});
    let tools = WithPockets(&game, read);
    let op = json!({"id": "op", "enemies": ["BEL"]});
    let mut state = State::default();
    let line = stuck_push_step(
        &mut state, &tools, "op", &op, &units, &roster, &wars, "l", START,
    )
    .unwrap()
    .expect("the pocket is attacked");
    assert!(line.contains("reduce:"), "{line}");
    let mv = game
        .orders()
        .into_iter()
        .find(|(n, _)| n == "hoi4_army_move")
        .unwrap();
    assert_eq!(mv.1["province_id"], json!(6583));
    assert_eq!(mv.1["divisions"], json!(["r13", "r12", "r11"]));
    assert_eq!(state.done[&key("op", "reduce_orders")], 1);
    // `pockets: false` leaves the pocket to the group's plan
    let game2 = Game::new();
    *game2.battles.borrow_mut() = game.battles.borrow().clone();
    *game2.supply.borrow_mut() = game.supply.borrow().clone();
    *game2.graph.borrow_mut() = game.graph.borrow().clone();
    let tools2 = WithPockets(&game2, tools.1.clone());
    let off = json!({"id": "op", "enemies": ["BEL"], "pockets": false});
    let mut state = State::default();
    assert!(
        stuck_push_step(&mut state, &tools2, "op", &off, &units, &roster, &wars, "l", START)
            .unwrap()
            .is_none()
    );
    assert!(game2.orders().iter().all(|(n, _)| n != "hoi4_army_move"));
}

/// J2e (11 Dec 2026): the declaration's tick sent four army orders by mouse, 22 s, about four game
/// days at speed 3, before Denmark and Norway went out. The game's clock, read live after each
/// order, ends the orders once PRE_HOLD has run.
#[test]
fn j2e_the_orders_before_the_declaration_stop_when_the_games_clock_passes_the_hold() {
    struct Clocked {
        hour: RefCell<i64>,
        calls: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Clocked {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            Ok(match name {
                "hoi4_armies" => json!({"armies": [
                    {"army": "A", "division_count": 6, "commander": "x", "states": {"51": 6}},
                    {"army": "B", "division_count": 6, "commander": "y", "states": {"42": 6}},
                    {"army": "C", "division_count": 6, "commander": "z", "states": {"56": 6}}]}),
                "hoi4_overview" => json!({"date": {"raw": *self.hour.borrow()}}),
                "hoi4_army_area_defense" => {
                    // one order by mouse: about 20 game hours at speed 3
                    *self.hour.borrow_mut() += 20;
                    json!({"receipt": {"status": "Verified"}})
                }
                _ => json!({"receipt": {"status": "Verified"}}),
            })
        }
    }
    let tools = Clocked {
        hour: RefCell::new(START),
        calls: RefCell::new(Vec::new()),
    };
    let mut state = State::default();
    let (sent, idle) =
        orders_before_declaration(&mut state, &tools, &json!({}), "l", START).unwrap();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(idle.len(), 2, "{idle:?}");
}

/// J2f (11 Dec 2026, plan leg-v3): op_weser_den's offensive for Armee Dänemark and Army 3 was
/// refused army_has_no_front on 04.01 and 04.03 (no border with a hostile state before the
/// war); the operation never read ready and would have held Denmark's declaration to 04.19.
#[test]
fn j2f_an_operation_whose_attack_stands_refused_holds_no_declaration() {
    let plan = json!({"operations": [{"id": "op_weser_den", "enemies": ["DEN"],
        "formations": [{"army": "Armee Dänemark", "role": "line"}, {"army": "Army 3", "role": "line"}]}]});
    let mut state = State::default();
    state.done.insert(key("op_weser_den", "prep"), 60796560);
    state.last_hour = super::super::date_hour("1940.4.9").unwrap() + 15;
    assert_eq!(
        unready(&state, &plan, "DEN").as_deref(),
        Some("op_weser_den")
    );
    state.oblige.op_refused.insert(
        ("Armee Dänemark".into(), "hoi4_army_offensive".into()),
        ("army_has_no_front".into(), String::new(), 60796624),
    );
    assert_eq!(unready(&state, &plan, "DEN"), None);
}

#[test]
fn j2e_the_declarations_burst_runs_only_its_own_operations() {
    // J2g (11 Dec 2026, tick ending 1796948435): Denmark's burst ran op_lowlands' Armee Süd detach (11.5 s)
    // before both declarations; J2e: in Denmark's and Norway's burst op_lowlands (HOL) sent
    // its second-echelon detach (19 s) before the declaration went out
    let game = Game::new();
    let plan = plan();
    let mut state = State::default();
    // op_pol has started its prepare; the burst is for a declaration on FRA (op_west's enemy)
    state.done.insert(key("op_pol", "prep"), START - DAY);
    state.done.insert("preexec".into(), START);
    state.done.insert(format!("{PRE_FOR}FRA"), START);
    let lines = burst(&mut state, &game, &plan, START);
    assert!(lines.is_empty(), "{lines:?}");
    assert!(game.orders().is_empty(), "{:?}", game.orders());
    // the burst over, op_pol prepares again
    let mut state = State::default();
    state.done.insert(key("op_pol", "prep"), START - DAY);
    assert!(!burst(&mut state, &game, &plan, START).is_empty());
}

#[test]
fn j2e_a_groups_offensive_goes_as_one_objective() {
    // J2e (11 Dec 2026): 'offensive of Army Group 3 through 912-99-911-37: false
    // army_group_not_army: ... its offensive goes only in process under its split-0 front (one
    // objective, no states list ...)', then to its armies: army_has_no_front x2
    struct Groups(RefCell<Vec<(String, Value)>>);
    impl Tools for Groups {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            match name {
                "hoi4_armies" => Ok(json!({
                    "armies": [{"army": "Armee Dänemark", "army_group": "Army Group 3", "division_count": 4},
                               {"army": "Army 3", "army_group": "Army Group 3", "division_count": 20}],
                    "army_groups": [{"army_group": "Army Group 3"}]})),
                "hoi4_army_offensive" if args["army"] == json!("Army Group 3") && args["states"].is_array() => {
                    Err(crate::error::Error::new("army_group_not_army", "one objective, no states list")
                        .with_data(json!({"army_group": "Army Group 3", "armies": ["Armee Dänemark", "Army 3"]})))
                }
                "hoi4_army_offensive" if args["army"] != json!("Army Group 3") => Err(
                    crate::error::Error::new("army_has_no_front", "an army group's front is not its own"),
                ),
                _ => Ok(json!({"receipt": {"status": "Verified"}})),
            }
        }
    }
    let tools = Groups(RefCell::new(Vec::new()));
    let mut state = State::default();
    let line = order(
        &mut state,
        &tools,
        "lease",
        "op_weser_den",
        "offensive of Army Group 3 through 912-99-911-37",
        "hoi4_army_offensive",
        json!({"army": "Army Group 3", "state_id": 99, "states": [912, 99, 911, 37]}),
    )
    .unwrap();
    assert!(line.contains(": true "), "{line}");
    let sent: Vec<Value> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_offensive")
        .map(|(_, a)| a.clone())
        .collect();
    // the line's list is refused, then the group takes one objective
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1]["army"], json!("Army Group 3"));
    assert_eq!(sent[1]["state_id"], json!(99));
    assert!(sent[1].get("states").is_none());
}

/// R-q18, J2n (11 Dec 2026, feed.jsonl seq 192-204, plan_state.json): op_lowlands ready since
/// 60796939; the pre-declaration burst of 05.13.11 (60797578) sent 'execute Army Group 2' to its
/// armies: Armee Pommern, Armee Mitte, Armee Süd; on 05.15.09 each was refused invalid_target
/// 'This army has no battle plan; draw a front line first', on 05.13 and 05.18 each 'waits'
/// / 'skipped' on that refusal. The game's own answers replayed through the operation's order:
/// the execute is a step only the war lets the game take, so op_lowlands holds no declaration on
/// HOL, BEL or LUX, neither the burst's wait for attackers nor the opening's hold; an execute the
/// game took (a peace step) clears it.
struct J2nExecute(RefCell<Vec<String>>, RefCell<bool>);
impl Tools for J2nExecute {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "hoi4_armies" {
            return Ok(json!({"armies": [
                {"army": "Armee Pommern", "army_group": "Army Group 2", "division_count": 18},
                {"army": "Armee Mitte", "army_group": "Army Group 2", "division_count": 18},
                {"army": "Armee Süd", "army_group": "Army Group 2", "division_count": 16}],
                "army_groups": [{"army_group": "Army Group 2"}]}));
        }
        if name == "hoi4_army_plan" && args.get("request_id").is_some() {
            self.0.borrow_mut().push(text(&args["army"]).to_string());
            if *self.1.borrow() {
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            return Err(crate::error::Error::new(
                "invalid_target",
                "This army has no battle plan; draw a front line first",
            ));
        }
        Ok(json!({}))
    }
}

#[test]
fn r_q18_j2n_an_execute_only_the_war_allows_holds_no_low_countries_declaration() {
    let plan = json!({"operations": [
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"], "execute_on": "at_war_with:HOL",
         "formations": [{"army": "Armee Pommern", "role": "line"}]}]});
    let tools = J2nExecute(RefCell::new(Vec::new()), RefCell::new(false));
    let mut state = State {
        army_only: vec!["hoi4_army_plan".to_string()],
        ..Default::default()
    };
    let burst = 60797578;
    state.last_hour = burst;
    for (k, v) in [
        ("op:op_lowlands:prep", 60796560),
        ("op:op_lowlands:primed", 60796939),
        ("op:op_lowlands:ready", 60796939),
        ("op:op_lowlands:prepending", burst),
    ] {
        state.done.insert(k.into(), v);
    }
    let line = order(
        &mut state,
        &tools,
        "l",
        "op_lowlands",
        "execute Army Group 2",
        "hoi4_army_plan",
        json!({"army": "Army Group 2", "execute": true}),
    )
    .unwrap();
    assert!(line.contains("Armee Pommern: false"), "{line}");
    assert_eq!(
        tools.0.borrow().len(),
        3,
        "the three armies' executes were sent"
    );
    assert!(state.done.contains_key("op:op_lowlands:warstep"));
    // the burst's wait for attackers and the opening's hold both pass
    assert!(pre_pending(&state, burst + 1).is_empty());
    for tag in ["HOL", "BEL", "LUX"] {
        assert_eq!(unready(&state, &plan, tag), None, "{tag}");
    }
    // 05.18: the repeats ('waits' on the refusal) keep the mark
    let _ = order(
        &mut state,
        &tools,
        "l",
        "op_lowlands",
        "execute Army Group 2",
        "hoi4_army_plan",
        json!({"army": "Army Group 2", "execute": true}),
    )
    .unwrap();
    assert!(state.done.contains_key("op:op_lowlands:warstep"));
    // an execute the game takes is a peace step: the attackers hold again until they read back
    *tools.1.borrow_mut() = true;
    state.oblige.op_refused.clear();
    state.failures.clear();
    let _ = order(
        &mut state,
        &tools,
        "l",
        "op_lowlands",
        "execute Army Group 2",
        "hoi4_army_plan",
        json!({"army": "Army Group 2", "execute": true}),
    )
    .unwrap();
    assert!(!state.done.contains_key("op:op_lowlands:warstep"));
    assert!(!pre_pending(&state, burst + 1).is_empty());
}

#[test]
fn r_q18_the_war_only_classes_by_tool_and_code() {
    let exec = json!({"army": "A", "execute": true});
    assert!(war_only_step("hoi4_army_plan", &exec, "invalid_target"));
    assert!(!war_only_step(
        "hoi4_army_plan",
        &json!({"army": "A"}),
        "invalid_target"
    ));
    assert!(war_only_step("hoi4_army_front", &json!({}), "no_border"));
    assert!(war_only_step(
        "hoi4_army_offensive",
        &json!({}),
        "army_has_no_front"
    ));
    assert!(!war_only_step(
        "hoi4_army_front",
        &json!({}),
        "input_geometry_unverified"
    ));
}

/// J2n (11 Dec 2026, plan.json and native.stderr [ops]): the four operations prepare from 04.01
/// (prepare_from capitulated:POL); op_france's first note came on 04.15 (60796963) and its first
/// order taken on 05.13, behind op_weser_den, op_weser_nor and op_lowlands, which acted in every
/// war turn, and 25 turns the tick's budget cut. The turn order: an operation with no turn for a
/// game day goes first (the one waiting longest first), so a turn cut by the budget resumes with
/// the ones it did not reach; otherwise the nearest dated declaration first. Function-level.
#[test]
fn j2n_every_preparing_operation_gets_its_turn_and_the_nearest_declaration_leads() {
    let plan = json!({
        "diplomacy": [
            {"id": "dip_declare_den", "action": "declare", "target": "DEN", "war_day": "1940.4.9"},
            {"id": "dip_declare_nor", "action": "declare", "target": "NOR", "war_day": "1940.4.9"},
            {"id": "dip_declare_hol", "action": "declare", "target": "HOL", "war_day": "1940.5.10"}],
        "operations": [
            {"id": "op_weser_den", "enemies": ["DEN"]},
            {"id": "op_weser_nor", "enemies": ["NOR"]},
            {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"]},
            {"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"]}]});
    let active: Vec<(String, Value)> = list(&plan, "operations")
        .iter()
        .map(|o| (text(&o["id"]).to_string(), o.clone()))
        .collect();
    let mut state = State::default();
    let start = 60796560; // 1940.04.01.01
                          // the first turn: none has had one: plan order among equals, DEN/NOR's date first
    assert_eq!(turn_order(&state, &plan, &active, start), vec![0, 1, 2, 3]);
    // the turn reached op_weser_den, op_weser_nor and op_lowlands; the budget cut it there
    for id in ["op_weser_den", "op_weser_nor", "op_lowlands"] {
        state.done.insert(format!("op:{id}:turn"), start);
    }
    let next = turn_order(&state, &plan, &active, start + 12);
    assert_eq!(
        next[0], 3,
        "op_france, never reached, goes first in the next turn"
    );
    // a day later all have had a turn within the day: the nearest declaration (DEN/NOR) leads
    state.done.insert("op:op_france:turn".into(), start + 12);
    for id in ["op_weser_den", "op_weser_nor", "op_lowlands"] {
        state.done.insert(format!("op:{id}:turn"), start + 20);
    }
    let then = turn_order(&state, &plan, &active, start + 30);
    assert_eq!(&then[..2], &[0, 1]);
    // op_france a full day without a turn: first again
    let later = turn_order(&state, &plan, &active, start + 12 + DAY);
    assert_eq!(later[0], 3);
}

/// J2n (feed.jsonl seq 204, 05.18.09): op_france's 'front of Army 5 near state 8: false
/// input_geometry_unverified' (its last peace step, nothing taken since 05.17.xx): after a game
/// day it holds no declaration on HOL, BEL, LUX and the step is named; a step taken resets it.
#[test]
fn j2n_a_hold_whose_steps_all_fail_for_a_day_ends() {
    let plan = json!({"operations": [
        {"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"], "execute_on": "at_war_with:HOL"}]});
    let mut state = State::default();
    state.done.insert("op:op_france:prep".into(), 60796560);
    let refused = 60797682;
    state.done.insert("op:op_france:undone".into(), refused);
    state.op_notes.insert(
        "op_france:undone".into(),
        "front of Army 5 near state 8: false input_geometry_unverified".into(),
    );
    state.last_hour = refused + 6;
    assert_eq!(unready(&state, &plan, "HOL").as_deref(), Some("op_france"));
    state.last_hour = refused + DAY;
    assert_eq!(unready(&state, &plan, "HOL"), None);
    assert!(stalled(&state, "op_france")
        .unwrap()
        .contains("front of Army 5 near state 8"));
}

/// J2n (native.stderr [ops]): op_france's 'clear Army Group 1 (its front stands off its own
/// piece [51]): drawn again: false deferred: the lanes have this tick's input' from 04.15
/// (60796963) to 04.24 and 'front of Armee West Nord near state 28: false deferred' from 04.26
/// (60797235) to 05.16: the operation's order owed the input goes first in the next turn, and
/// once owed half a game day the war's turn takes the input (`input_owed_since`, plan_run
/// by_command_turn's overdue); the order taken clears it. Function-level.
#[test]
fn j2n_an_operation_order_deferred_for_the_input_is_owed_it_within_a_day() {
    struct Deferring;
    impl Tools for Deferring {
        fn call(&self, _: &str, _: &Value) -> Result<Value> {
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let plan = json!({"operations": [
        {"id": "op_weser_den", "enemies": ["DEN"]},
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"]},
        {"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"]}]});
    let active: Vec<(String, Value)> = list(&plan, "operations")
        .iter()
        .map(|o| (text(&o["id"]).to_string(), o.clone()))
        .collect();
    let first = 60796963;
    let mut state = State {
        last_hour: first,
        ..Default::default()
    };
    for id in ["op_weser_den", "op_lowlands", "op_france"] {
        state.done.insert(format!("op:{id}:turn"), first);
    }
    // the war's turn by command alone: the mouse order waits
    state.sched.input_yield = true;
    super::super::note_tool_input("hoi4_army_front", true);
    let line = order(
        &mut state,
        &Deferring,
        "l",
        "op_france",
        "front of Armee West Nord near state 28",
        "hoi4_army_front",
        json!({"army": "Armee West Nord", "state_id": 28}),
    )
    .unwrap();
    assert!(
        line.contains("deferred: the lanes have this tick's input"),
        "{line}"
    );
    assert_eq!(input_owed_since(&state), Some(first));
    // the next turn: op_france first
    assert_eq!(turn_order(&state, &plan, &active, first + 6)[0], 2);
    // owed half a day: the war's turn takes the input
    state.sched.input_yield = false;
    state.last_hour = first + INPUT_OWED_LIMIT;
    let line = order(
        &mut state,
        &Deferring,
        "l",
        "op_france",
        "front of Armee West Nord near state 28",
        "hoi4_army_front",
        json!({"army": "Armee West Nord", "state_id": 28}),
    )
    .unwrap();
    assert!(line.contains("true"), "{line}");
    assert_eq!(
        input_owed_since(&state),
        None,
        "taken within the day: no longer owed"
    );
}

/// J3b fault A (11 Dec 2026, 05.11.06 and 05.12.12: 'Armee Pommern stands on no border with a
/// hostile state (its states [51, 56]): no front of its own; not asked again' after the
/// declaration on Holland made that border): an own-front refusal read in peace is kept only
/// while its world holds; the declaration that makes the border asks for the front again in the
/// next order, not a day later and not never.
#[test]
fn a_front_refusal_read_before_the_declaration_is_dropped_by_it() {
    struct Server(RefCell<Vec<(String, Value)>>, RefCell<bool>, RefCell<bool>);
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            let war = *self.1.borrow();
            if name == "hoi4_army_front" && war {
                *self.2.borrow_mut() = true;
            }
            match name {
                "hoi4_armies" => {
                    return Ok(json!({"armies": [
                        {"army": "Armee Pommern", "army_group": "Army Group 2", "states": {"51": 4, "56": 2}, "division_count": 6}],
                        "army_groups": [{"army_group": "Army Group 2", "armies": ["Armee Pommern"]}]}))
                }
                "hoi4_wars" => {
                    let n: Vec<i64> = if war { vec![36] } else { vec![] };
                    return Ok(
                        json!({"borders": [{"hostile": war, "neighbour_states": [36]},
                        {"hostile": true, "neighbour_states": n}]}),
                    );
                }
                "hoi4_province_graph" => {
                    return Ok(json!({"provinces": [
                        {"province": 510, "state_id": 51, "borders": [{"province": 360}]},
                        {"province": 560, "state_id": 56, "borders": []},
                        {"province": 360, "state_id": 36, "borders": []}]}))
                }
                _ => {}
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("Army Group 2") {
                let mut data = json!({});
                data["armies"] = json!(["Armee Pommern"]);
                data["army_fronts"] = json!([{"army": "Armee Pommern", "fronts": []}]);
                return Err(
                    crate::error::Error::new("army_group_not_army", "group").with_data(data)
                );
            }
            if name == "hoi4_army_offensive" && !*self.2.borrow() {
                return Err(crate::error::Error::new("army_has_no_front", "no front"));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Server(
        RefCell::new(Vec::new()),
        RefCell::new(false),
        RefCell::new(false),
    );
    let mut state = State {
        last_hour: super::super::date_hour("1940.5.10").unwrap(),
        ..Default::default()
    };
    let go = |state: &mut State| {
        order(
            state,
            &tools,
            "lease",
            "op_lowlands",
            "offensive of Army Group 2 through 36",
            "hoi4_army_offensive",
            json!({"army": "Army Group 2", "state_id": 36, "states": [36]}),
        )
        .unwrap()
    };
    let peace = go(&mut state);
    assert!(peace.contains("stands on no border"), "{peace}");
    // the declaration on Holland: the border is hostile an hour later
    *tools.1.borrow_mut() = true;
    state.war_active = true;
    state.last_hour += 1;
    tools.0.borrow_mut().clear();
    let war = go(&mut state);
    let fronts: Vec<Value> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_front" && a["army"] == json!("Armee Pommern"))
        .map(|(_, a)| a.clone())
        .collect();
    assert!(
        !war.contains("not asked again") && fronts.iter().any(|a| a["state_id"] == json!(36)),
        "{war} / {fronts:?}"
    );
}

/// J3b (05.12.12: Army Group 1's offensive read 'true' because one army took it; Army 1's stroke
/// was refused input_readback_failed and the line was not asked of it again for 27 days): an
/// army that did not take its group's fanned-out offensive stays owed, and the next fan-out of
/// the same order goes to it alone.
#[test]
fn an_army_that_missed_its_groups_offensive_is_owed_it() {
    struct Server(RefCell<Vec<(String, Value)>>);
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.0.borrow_mut().push((name.to_string(), args.clone()));
            if let Some(r) = border_reads(name) {
                return Ok(r);
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("Heeresgruppe Nord") {
                let data = json!({"armies": ["Armee Nord", "3. Armee"], "army_fronts": []});
                return Err(
                    crate::error::Error::new("army_group_not_army", "group").with_data(data)
                );
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("3. Armee") {
                return Err(crate::error::Error::new(
                    "input_readback_failed",
                    "expected game change not observed",
                ));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Server(RefCell::new(Vec::new()));
    let mut state = State {
        last_hour: super::super::date_hour("1940.5.12").unwrap(),
        ..Default::default()
    };
    let args = json!({"army": "Heeresgruppe Nord", "state_id": 78, "states": [78]});
    let go = |state: &mut State| {
        order(
            state,
            &tools,
            "lease",
            "op_france",
            "offensive of Heeresgruppe Nord through 78",
            "hoi4_army_offensive",
            args.clone(),
        )
        .unwrap()
    };
    go(&mut state);
    assert_eq!(
        owed_armies(&state, "op_france", "Heeresgruppe Nord"),
        ["3. Armee"]
    );
    state.last_hour += DAY + 1;
    tools.0.borrow_mut().clear();
    let again = go(&mut state);
    let sent: Vec<String> = tools
        .0
        .borrow()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_offensive" && a.get("request_id").is_some())
        .map(|(_, a)| text(&a["army"]).to_string())
        .collect();
    assert!(
        !sent.is_empty() && sent.iter().all(|a| a == "3. Armee"),
        "{sent:?} / {again}"
    );
}

/// J3c (11 Dec 2026, 05.12.20, two days into the war with Holland): a fresh ask answered 'Armee
/// Pommern stands on no border with a hostile state (its states [51, 56])' while the recorded
/// hoi4_wars read Holland hostile across own states [51, 56, 57]. The province graph lists the
/// provinces of the states it is asked for only (launch/macos.rs `province_graph_answer`), and
/// the army's own front asked it for the army's states alone. With J3c's recorded reads (the
/// armies' states, the borders) and a graph of that shape, every army of the group gets its own
/// front on the Dutch border.
#[test]
fn j3c_an_armys_own_front_finds_the_hostile_border_its_states_touch() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-j3c/border_reads.json"
    ))
    .unwrap();
    // provinces of 51, 56 and 57 touching provinces of Holland's 35 and 36 (the graph's shape)
    let provinces: Vec<(i64, i64, Vec<i64>)> = vec![
        (5100, 51, vec![3600, 5600]),
        (5600, 56, vec![3600, 3500, 5100, 5700]),
        (5700, 57, vec![3500, 5600]),
        (3600, 36, vec![5100, 5600, 3500]),
        (3500, 35, vec![5600, 5700, 3600]),
    ];
    struct Server(
        Value,
        Vec<(i64, i64, Vec<i64>)>,
        RefCell<Vec<(String, Value)>>,
        RefCell<Vec<String>>,
    );
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.2.borrow_mut().push((name.to_string(), args.clone()));
            match name {
                "hoi4_wars" | "hoi4_armies" => return Ok(self.0[name].clone()),
                "hoi4_province_graph" => {
                    let asked: Vec<i64> = args["states"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .collect();
                    let rows: Vec<Value> = self
                        .1
                        .iter()
                        .filter(|(_, s, _)| asked.contains(s))
                        .map(|(p, s, n)| json!({"province": p, "state_id": s,
                            "borders": n.iter().map(|q| json!({"province": q})).collect::<Vec<_>>()}))
                        .collect();
                    return Ok(json!({"provinces": rows}));
                }
                _ => {}
            }
            let army = text(&args["army"]).to_string();
            if name == "hoi4_army_offensive" && army == "Army Group 2" {
                let data = json!({"armies": ["Armee Pommern", "Armee Mitte", "Armee Süd"],
                    "army_fronts": [{"army": "Armee Pommern", "fronts": []},
                        {"army": "Armee Mitte", "fronts": []}, {"army": "Armee Süd", "fronts": []}]});
                return Err(
                    crate::error::Error::new("army_group_not_army", "group").with_data(data)
                );
            }
            if name == "hoi4_army_front" {
                self.3.borrow_mut().push(army.clone());
            }
            if name == "hoi4_army_offensive" && !self.3.borrow().contains(&army) {
                return Err(crate::error::Error::new(
                    "army_has_no_front",
                    "no front of its own",
                ));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Server(
        fx,
        provinces,
        RefCell::new(Vec::new()),
        RefCell::new(Vec::new()),
    );
    let mut state = State {
        last_hour: super::super::date_hour("1940.5.12").unwrap() + 20,
        war_active: true,
        ..Default::default()
    };
    let out = order(
        &mut state,
        &tools,
        "lease",
        "op_lowlands",
        "offensive of Army Group 2 through 36",
        "hoi4_army_offensive",
        json!({"army": "Army Group 2", "state_id": 36, "states": [36]}),
    )
    .unwrap();
    let fronts: Vec<(String, Value)> = tools
        .2
        .borrow()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_front" && a.get("request_id").is_some())
        .map(|(_, a)| (text(&a["army"]).to_string(), a["state_id"].clone()))
        .collect();
    for army in ["Armee Pommern", "Armee Mitte", "Armee Süd"] {
        assert!(
            fronts
                .iter()
                .any(|(a, s)| a == army && (s == &json!(35) || s == &json!(36))),
            "{army}: {fronts:?} / {out}"
        );
    }
    assert!(!out.contains("stands on no border"), "{out}");
}

/// J3c (coordinator 9): an offensive no army of the group could be given at war (each refused for
/// want of a front or a border) is a failing operation the same day, not on day 9.7.
#[test]
fn j3c_an_attack_no_army_can_take_is_raised_failing_at_once() {
    struct Server;
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            match name {
                "hoi4_armies" => {
                    return Ok(json!({"armies": [{"army": "Armee Nord", "army_group": "HG",
                        "states": {"5": 3}, "division_count": 3}]}))
                }
                "hoi4_wars" => return Ok(json!({"borders": []})),
                "hoi4_province_graph" => return Ok(json!({"provinces": []})),
                _ => {}
            }
            if name == "hoi4_army_offensive" && args["army"] == json!("HG") {
                let data = json!({"armies": ["Armee Nord"],
                    "army_fronts": [{"army": "Armee Nord", "fronts": []}]});
                return Err(
                    crate::error::Error::new("army_group_not_army", "group").with_data(data)
                );
            }
            if name == "hoi4_army_offensive" {
                return Err(crate::error::Error::new("army_has_no_front", "no front"));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let mut state = State {
        last_hour: super::super::date_hour("1940.5.11").unwrap(),
        war_active: true,
        ..Default::default()
    };
    let out = order(
        &mut state,
        &Server,
        "lease",
        "op_x",
        "offensive of HG through 36",
        "hoi4_army_offensive",
        json!({"army": "HG", "state_id": 36}),
    )
    .unwrap();
    assert!(
        state.op_notes.contains_key("op_x:notgiven")
            && state.done.contains_key(&key("op_x", "notgiven")),
        "{out}"
    );
}

/// J3d (11 Dec 2026, the daily reads of 05.16.22, war day 6): Armee Mitte (11 divisions) and
/// Armee West Süd held no order (battle_plan_orders 0, plan_executing false) and none of their
/// divisions stood on an executing front; Army Group 2's executing front held only Armee
/// Pommern's 3 and Armee Süd's 2. The outcome rule reads that once a game day and gives each
/// army that does not attack its own front on the hostile border and executes it, past the
/// remembered refusals (an own-front memory and an unchanged-refusal wait on Armee Mitte here).
/// The armies no formation names (Army 3, 8, 14, 16) are read too, and a war new to the rule
/// has every army not attacking offered in the same call (its first day).
#[test]
fn j3d_every_attacking_army_that_holds_no_executing_order_gets_one() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-j3d/outcome_reads.json"
    ))
    .unwrap();
    // provinces of the own border states and Holland's 35 and 36 (the graph lists asked states)
    let provinces: Vec<(i64, i64, Vec<i64>)> = vec![
        (4200, 42, vec![9800, 5100]),
        (5100, 51, vec![3600, 5600, 4200, 9800]),
        (5600, 56, vec![3600, 3500, 5100, 5700]),
        (5700, 57, vec![3500, 5600]),
        (3600, 36, vec![5100, 5600, 3500]),
        (3500, 35, vec![5600, 5700, 3600]),
        (9800, 980, vec![4200, 5100]),
    ];
    struct Server(
        Value,
        Vec<(i64, i64, Vec<i64>)>,
        RefCell<Vec<(String, Value)>>,
    );
    impl Tools for Server {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.2.borrow_mut().push((name.to_string(), args.clone()));
            match name {
                "hoi4_wars" | "hoi4_armies" => Ok(self.0[name].clone()),
                "hoi4_province_graph" => {
                    let asked: Vec<i64> = args["states"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .collect();
                    let rows: Vec<Value> = self
                        .1
                        .iter()
                        .filter(|(_, s, _)| asked.contains(s))
                        .map(|(p, s, n)| json!({"province": p, "state_id": s,
                            "borders": n.iter().map(|q| json!({"province": q})).collect::<Vec<_>>()}))
                        .collect();
                    Ok(json!({"provinces": rows}))
                }
                _ => Ok(json!({"receipt": {"status": "Verified"}})),
            }
        }
    }
    let tools = Server(fx, provinces, RefCell::new(Vec::new()));
    let plan = json!({"operations": [
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"], "formations": [
            {"army": "Armee Pommern", "role": "line"}, {"army": "Armee Mitte", "role": "line"},
            {"army": "Armee Süd", "role": "line"}]},
        {"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"], "formations": [
            {"army": "Panzergruppe Ost", "role": "mobile"}, {"army": "Armee West Süd", "role": "line"},
            {"army": "Armee Nord", "role": "line"}]}]});
    let now = super::super::date_hour("1940.5.16").unwrap() + 22;
    let mut state = State {
        last_hour: now,
        war_active: true,
        ..Default::default()
    };
    // the memories J3d held: the own front refused before, and the unchanged-refusal wait
    state.oblige.front_refused.insert(
        "Armee Mitte".into(),
        (
            "Armee Mitte stands on no border with a hostile state".into(),
            "x".into(),
        ),
    );
    state.oblige.op_refused.insert(
        ("Armee Mitte".into(), "hoi4_army_offensive".into()),
        ("army_has_no_front".into(), "[]/0".into(), now),
    );
    // the war is new to the rule: every army not attacking is offered in the first call
    let lines: Vec<String> = outcome_step(&mut state, &tools, &plan, "lease", now)
        .unwrap()
        .into_iter()
        .collect();
    let sent = tools.2.borrow();
    let given = |army: &str, tool: &str| {
        sent.iter()
            .any(|(n, a)| n == tool && a.get("request_id").is_some() && a["army"] == json!(army))
    };
    // the named armies, and (coordinator 9, 16:40) the armies no formation names: Army 8 in
    // Army Group 1, Army 3, 14 and 16 on the Dutch and Belgian border with no order at all
    for army in [
        "Armee Mitte",
        "Armee West Süd",
        "Army 8",
        "Army 3",
        "Army 14",
        "Army 16",
    ] {
        assert!(
            given(army, "hoi4_army_front") && given(army, "hoi4_army_plan"),
            "{army}: {lines:?}"
        );
    }
    // Armee Nord and Panzergruppe Ost execute their own fronts; Armee Pommern (3 of 3) and Armee
    // Süd (2 of 2) stand on Army Group 2's executing front: they attack
    for army in [
        "Armee Nord",
        "Panzergruppe Ost",
        "Armee Pommern",
        "Armee Süd",
    ] {
        assert!(!given(army, "hoi4_army_front"), "{army} attacks: {lines:?}");
    }
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("outcome rule: Armee Mitte")
                && l.contains("own_front_refused_before")
                && l.contains("hoi4_army_offensive waits")),
        "{lines:?}"
    );
    drop(sent);
    // once a game day: nothing more today
    assert_eq!(
        outcome_step(&mut state, &tools, &plan, "lease", now + 1).unwrap(),
        None
    );
}

/// J3d item 4 (J3b 06.25-07.10: Army 5's offensive into Luxembourg executed, planning 0.58, its
/// division in province 11435 out of combat for 15 days, nothing raised): from the recorded
/// daily reads, the stand is raised `attack_stalled` once it has lasted three game days, once,
/// with the strength on the Luxembourg border the reads show as its cause.
#[test]
fn j3d_an_executing_attack_that_neither_moves_nor_fights_is_raised_stalled() {
    let fx: Value =
        serde_json::from_str(include_str!("../../tests/replay/live-j3d/stall_reads.json")).unwrap();
    struct Server(RefCell<Value>);
    impl Tools for Server {
        fn call(&self, name: &str, _args: &Value) -> Result<Value> {
            let r = self.0.borrow();
            Ok(if r[name].is_null() {
                json!({"provinces": []})
            } else {
                r[name].clone()
            })
        }
    }
    let reads = list(&fx, "reads").to_vec();
    let tools = Server(RefCell::new(reads[0].clone()));
    let plan = json!({"operations": [{"id": "op_lux", "enemies": ["LUX"],
        "formations": [{"army": "Army 5", "role": "line"}]}]});
    let hours = [
        super::super::date_hour("1940.6.25").unwrap() + 9,
        super::super::date_hour("1940.6.28").unwrap(),
        super::super::date_hour("1940.6.30").unwrap() + 12,
    ];
    let mut state = State {
        war_active: true,
        ..Default::default()
    };
    let mut said = Vec::new();
    for (i, now) in hours.iter().enumerate() {
        *tools.0.borrow_mut() = reads[i].clone();
        state.last_hour = *now;
        said.push(outcome_step(&mut state, &tools, &plan, "l", *now).unwrap());
    }
    assert!(said[0].is_none() && said[1].is_none(), "{said:?}");
    let line = said[2].clone().unwrap_or_default();
    assert!(
        line.contains("attack_stalled: Army 5") && line.contains("strength 19 own to 17 LUX"),
        "{line}"
    );
    assert!(state.op_notes.contains_key("op_lux:stalled:Army 5"));
    // the same stand is not raised again the next day
    let next = hours[2] + DAY;
    state.last_hour = next;
    assert!(outcome_step(&mut state, &tools, &plan, "l", next)
        .unwrap()
        .is_none_or(|l| !l.contains("attack_stalled")));
}

/// DRESS-q26 (05.13-05.29: the oblige stopped Army 16's losing attack 14 times and the outcome
/// rule executed it again 11 times, a stop and an execute a day): an army the obliged responder
/// stopped rests until its hold ends; the outcome rule does not offer it an attack meanwhile.
#[test]
fn dress_an_army_the_oblige_stopped_is_not_executed_again_by_the_outcome_rule() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-j3d/outcome_reads.json"
    ))
    .unwrap();
    let plan = json!({"operations": [
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"], "formations": [
            {"army": "Armee Pommern", "role": "line"}, {"army": "Armee Mitte", "role": "line"},
            {"army": "Armee Süd", "role": "line"}]}]});
    let now = super::super::date_hour("1940.5.16").unwrap() + 22;
    let mut state = State {
        last_hour: now,
        war_active: true,
        ..Default::default()
    };
    let wars = &fx["hoi4_wars"];
    let fighting = war_tags(wars);
    let idle = not_attacking(&state, &plan, &fx["hoi4_armies"], wars, &fighting);
    assert!(idle.iter().any(|(a, _)| a == "Armee Mitte"), "{idle:?}");
    state.war_cool.insert("Armee Mitte".into(), now + 3 * DAY);
    let idle = not_attacking(&state, &plan, &fx["hoi4_armies"], wars, &fighting);
    assert!(!idle.iter().any(|(a, _)| a == "Armee Mitte"), "{idle:?}");
    // the hold over, it is offered again
    state.last_hour = now + 4 * DAY;
    let idle = not_attacking(&state, &plan, &fx["hoi4_armies"], wars, &fighting);
    assert!(idle.iter().any(|(a, _)| a == "Armee Mitte"), "{idle:?}");
}

/// A fake server over recorded reads: answers the named reads from `reads`, records every
/// order and verifies it; `refuse` names a tool it refuses with `inproc_refused`.
struct Replay {
    reads: Value,
    sent: RefCell<Vec<(String, Value)>>,
    refuse: Option<&'static str>,
}
impl Tools for Replay {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if !self.reads[name].is_null() {
            return Ok(self.reads[name].clone());
        }
        if name == "hoi4_province_graph" {
            return Ok(json!({"provinces": []}));
        }
        if args.get("request_id").is_some() {
            self.sent
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            if self.refuse == Some(name) {
                return Err(crate::error::Error::new(
                    "inproc_refused",
                    "refused in process",
                ));
            }
            return Ok(json!({"receipt": {"status": "Verified"}}));
        }
        Ok(json!({}))
    }
}

/// DRESS-q26 tempo cause 1 (05.10-05.28: Army Group 1's fronts on [42, 51] and [42] held no
/// offensive at war; its arrow to 35 and Army Group 2's arrow to 7 read 0 of 1 for 18 days):
/// from the 05.18 reads, a front of an attacking group without an offensive gets one to the
/// state across it with the best odds (Belgium's 980: 66 own to 7), and an arrow whose line and
/// target read the same for the days the plan's checkpoint lead gives (cp_1940_lowlands: 21
/// days from the war over 3 items) is given a new one.
#[test]
fn dress_a_front_without_an_arrow_and_a_stale_arrow_are_drawn_again() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-dress/tempo_reads.json"
    ))
    .unwrap();
    let tools = Replay {
        reads: fx["arrows"].clone(),
        sent: RefCell::new(Vec::new()),
        refuse: None,
    };
    let plan = json!({"checkpoints": [{"id": "cp_1940_lowlands", "by": "1940.5.31",
        "must": ["capitulated:HOL", "capitulated:BEL", "capitulated:LUX"]}],
        "operations": [{"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"]},
                       {"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"]}]});
    let war = super::super::date_hour("1940.5.10").unwrap() + 20;
    let mut state = State {
        war_active: true,
        ..Default::default()
    };
    state.done.insert(format!("{OUTCOME_WAR}BEL,HOL,LUX"), war);
    assert_eq!(
        arrow_patience(&plan, war, war + DAY).map(|p| p / DAY),
        Some(6)
    );
    let roster = fx["arrows"]["hoi4_armies"].clone();
    let wars = fx["arrows"]["hoi4_wars"].clone();
    // 05.11: Army Group 1's front 358 on [42, 51] has no offensive: one to 980
    let first = war + 15;
    state.last_hour = first;
    let said = arrow_watch(&mut state, &tools, &plan, "l", first, &roster, &wars).unwrap();
    assert!(
        said.iter()
            .any(|l| l.contains("front 358") && l.contains("offensive to 980")),
        "{said:?}"
    );
    // 05.18: the arrows to 35 and 7 read the same for 7 days: each group gets a new arrow
    let later = super::super::date_hour("1940.5.18").unwrap() + 12;
    state.last_hour = later;
    let said = arrow_watch(&mut state, &tools, &plan, "l", later, &roster, &wars).unwrap();
    assert!(said.iter().any(|l| l.contains("arrow to [35]")), "{said:?}");
    assert!(said.iter().any(|l| l.contains("arrow to [7]")), "{said:?}");
    let offensives = tools
        .sent
        .borrow()
        .iter()
        .filter(|(n, a)| n == "hoi4_army_offensive" && a["state_id"] == json!(980))
        .count();
    assert!(offensives >= 3, "{:?}", tools.sent.borrow());
    // the same line is not drawn twice
    let again = later + DAY;
    state.last_hour = again;
    let said = arrow_watch(&mut state, &tools, &plan, "l", again, &roster, &wars).unwrap();
    assert!(
        !said
            .iter()
            .any(|l| l.contains("front 358") || l.contains("arrow to [35]")),
        "{said:?}"
    );
}

/// DRESS-q26 tempo cause 2 (05.28: 14 divisions in province 3488 at 10.2 supply against 27.3
/// demand): the stack keeps what the supply carries and the out-of-combat rest of each army
/// steps back to a state of its army behind the line, inside the same army.
#[test]
fn dress_an_overdrawn_stack_keeps_what_its_supply_carries() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-dress/tempo_reads.json"
    ))
    .unwrap();
    let tools = Replay {
        reads: fx["overdraw"].clone(),
        sent: RefCell::new(Vec::new()),
        refuse: None,
    };
    let now = super::super::date_hour("1940.5.28").unwrap() + 6;
    let mut state = State {
        war_active: true,
        last_hour: now,
        ..Default::default()
    };
    let roster = fx["overdraw"]["hoi4_armies"].clone();
    let wars = fx["overdraw"]["hoi4_wars"].clone();
    let said = overdraw_watch(&mut state, &tools, "l", now, &roster, &wars).unwrap();
    let moves: Vec<(String, Value)> = tools
        .sent
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_move")
        .cloned()
        .collect();
    assert!(
        said.iter().any(|l| l.contains("province 3488 carries")),
        "{said:?}"
    );
    let pz = moves
        .iter()
        .find(|(_, a)| a["army"] == json!("Panzergruppe Ost"))
        .expect("Panzergruppe Ost steps back");
    assert_eq!(pz.1["state_id"], json!(51));
    let moved: usize = moves
        .iter()
        .map(|(_, a)| a["divisions"].as_array().map_or(0, Vec::len))
        .sum();
    // 14 there, 5 carried: at most 9 step back, none in combat
    assert!(moved > 0 && moved <= 9, "{moves:?}");
    // once a day
    assert!(
        overdraw_watch(&mut state, &tools, "l", now + 1, &roster, &wars)
            .unwrap()
            .is_empty()
    );
}

/// DRESS-q26 (Army Group 1's offensive through 35 waited "refused inproc_refused and nothing
/// changed since"): at war a refusal of the input route does not hold the next order.
#[test]
fn dress_an_input_route_refusal_does_not_hold_an_order_at_war() {
    let tools = Replay {
        reads: json!({"hoi4_armies": {"armies": [{"army": "Army 1", "division_count": 3,
            "states": {"51": 3}, "plan": [{"id": 9, "kind": "front"}]}]},
            "hoi4_wars": {"borders": []}}),
        sent: RefCell::new(Vec::new()),
        refuse: Some("hoi4_army_offensive"),
    };
    let mut state = State {
        war_active: true,
        last_hour: START,
        ..Default::default()
    };
    let args = json!({"army": "Army 1", "state_id": 35});
    for _ in 0..2 {
        let _ = order(
            &mut state,
            &tools,
            "l",
            "op",
            "offensive of Army 1 through 35",
            "hoi4_army_offensive",
            args.clone(),
        );
        state.ledger_forget("hoi4_army_offensive", &args);
    }
    let sent = tools
        .sent
        .borrow()
        .iter()
        .filter(|(n, _)| n == "hoi4_army_offensive")
        .count();
    assert_eq!(sent, 2, "{:?}", tools.sent.borrow());
}

/// Reads keyed by tool, and by `<tool>:<query>` where a query is given; orders recorded.
struct Keyed {
    reads: RefCell<Value>,
    sent: RefCell<Vec<(String, Value)>>,
}
impl Tools for Keyed {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if args.get("request_id").is_some() {
            self.sent
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            return Ok(json!({"receipt": {"status": "Verified"}}));
        }
        let reads = self.reads.borrow();
        if let Some(q) = args["query"].as_str() {
            let v = &reads[format!("{name}:{q}").as_str()];
            if !v.is_null() {
                return Ok(v.clone());
            }
        }
        let v = &reads[name];
        Ok(if v.is_null() { json!({}) } else { v.clone() })
    }
}

/// THE POCKET (coordinator 9, 11 Dec: the fault that ended the 6 Dec stream). Poland
/// capitulated with two provinces of conquered Warszawa still its own and cut off: at
/// 63bb0ddf op_poland counted it out (no state on our border, capitulated) and nothing faced
/// the pocket. Now the pocket is a duty: the nearest army is released from its operation and
/// moves a detachment onto it, measured again at the deadline (the next army joins); Poland is
/// back in its operation while the pocket stands, and out once it is gone.
#[test]
fn pocket_a_capitulated_enemy_s_pocket_in_conquered_land_is_cleared_and_keeps_it_in() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-pocket/poland_pocket.json"
    ))
    .unwrap();
    let tools = Keyed {
        reads: RefCell::new(fx.clone()),
        sent: RefCell::new(Vec::new()),
    };
    let plan = json!({"war": {"me": "GER"}});
    let now = super::super::date_hour("1939.10.6").unwrap() + 6;
    let mut state = State {
        war_active: true,
        last_hour: now,
        ..Default::default()
    };
    state
        .op_owned
        .insert("Army 3".to_string(), "op_poland".to_string());
    state
        .done
        .insert(key("op_poland", "fought:POL"), now - 30 * DAY);
    let wars = fx["hoi4_wars"].clone();
    let roster = fx["hoi4_armies"].clone();
    let at_war: Vec<String> = vec!["POL".into(), "FRA".into(), "ENG".into(), "HOL".into()];
    // Holland capitulated before (op_lowlands counted it out)
    state
        .done
        .insert(key("op_lowlands", "fought:HOL"), now - 20 * DAY);
    assert!(enemy_out(
        &mut state,
        &tools,
        "op_lowlands",
        &wars,
        &at_war,
        "HOL",
        now
    ));
    // as at 63bb0ddf: capitulated, no state on our border: out
    assert!(enemy_out(
        &mut state,
        &tools,
        "op_poland",
        &wars,
        &at_war,
        "POL",
        now
    ));
    // the capitulation's pocket read: Army 3 (in and beside Warszawa) leaves op_poland and moves
    // its out-of-combat divisions, those in Warszawa first, onto 3544
    let said = pocket_watch(
        &mut state, &tools, &plan, "l", now, &roster, &wars, &at_war, true,
    )
    .unwrap();
    let moves = |tools: &Keyed| -> Vec<Value> {
        tools
            .sent
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_army_move")
            .map(|(_, a)| a.clone())
            .collect()
    };
    let m = moves(&tools);
    assert_eq!(m.len(), 1, "{said:?}");
    assert_eq!(m[0]["army"], json!("Army 3"));
    assert_eq!(m[0]["state_id"], json!(10));
    assert_eq!(m[0]["province_id"], json!(3544));
    let ids: Vec<&str> = m[0]["divisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(ids.len(), POCKET_DIVISIONS);
    assert_eq!(&ids[..2], &["3.2", "3.3"]);
    assert!(!ids.contains(&"3.1"), "a division in combat stays");
    assert!(!state.op_owned.contains_key("Army 3"));
    assert!(said
        .iter()
        .any(|l| l.contains("pocket of POL at province 3544")));
    // BACK IN before it re-emerges: op_poland faces Poland again while the pocket stands
    assert!(!enemy_out(
        &mut state,
        &tools,
        "op_poland",
        &wars,
        &at_war,
        "POL",
        now + 1
    ));
    assert!(!state.done.contains_key(&key("op_poland", "out:POL")));
    // a day on, inside its deadline: nothing more is sent
    pocket_watch(
        &mut state,
        &tools,
        &plan,
        "l",
        now + DAY,
        &roster,
        &wars,
        &at_war,
        false,
    )
    .unwrap();
    assert_eq!(moves(&tools).len(), 1);
    // past the deadline and still standing: the next nearest army joins; Army 4 holds an
    // executing offensive and is never taken, so Army 6 goes
    let later = now + POCKET_DEADLINE + 1;
    let said = pocket_watch(
        &mut state, &tools, &plan, "l", later, &roster, &wars, &at_war, false,
    )
    .unwrap();
    let m = moves(&tools);
    assert_eq!(m.len(), 2, "{said:?}");
    assert_eq!(m[1]["army"], json!("Army 6"));
    assert!(said.iter().any(|l| l.contains("still standing")));
    assert!(!enemy_out(
        &mut state,
        &tools,
        "op_poland",
        &wars,
        &at_war,
        "POL",
        later
    ));
    // the pocket is ours: its records end and Poland is out again
    tools.reads.borrow_mut()["hoi4_pockets"]["pockets"] = json!([]);
    let gone = later + DAY + 1;
    pocket_watch(
        &mut state, &tools, &plan, "l", gone, &roster, &wars, &at_war, false,
    )
    .unwrap();
    assert!(!state.done.keys().any(|k| k.starts_with("oppocket:of:")
        || k.starts_with("oppocket:sent:")
        || k.starts_with("oppocket:tried:")));
    assert!(enemy_out(
        &mut state,
        &tools,
        "op_poland",
        &wars,
        &at_war,
        "POL",
        gone
    ));
}

/// The owner (11 Dec 2026): "just make sure maginot will not be attacked from day one on full
/// force". From the DRESS-q26 05.18 border read: a front on 978 faces only French 28 (36 own to 27,
/// 1.33): with a bunker of level 5 on the crossing it gets no arrow and holds; without the
/// bunker it does; front 358 on [42, 51] still goes to Belgian 980 (66 to 7).
#[test]
fn dress_a_front_facing_only_a_fortified_line_gets_no_arrow() {
    let fx: Value = serde_json::from_str(include_str!(
        "../../tests/replay/live-dress/tempo_reads.json"
    ))
    .unwrap();
    let wars = fx["arrows"]["hoi4_wars"].clone();
    let graph = |level: i64| {
        json!({"provinces": [
            {"province": 100, "state_id": 28, "terrain": "forest",
             "forts_in_history": [{"building": "bunker", "level": level}],
             "borders": [{"province": 200}]},
            {"province": 200, "state_id": 978, "terrain": "plains", "borders": [{"province": 100}]},
            {"province": 300, "state_id": 980, "terrain": "plains", "borders": [{"province": 400}]},
            {"province": 400, "state_id": 42, "terrain": "plains", "borders": [{"province": 300}]}]})
    };
    assert_eq!(arrow_target(&wars, &graph(5), &[978], &[]), None);
    assert_eq!(
        arrow_target(&wars, &graph(0), &[978], &[]).map(|t| t.0),
        Some(28)
    );
    assert_eq!(
        arrow_target(&wars, &graph(5), &[42, 51], &[]).map(|t| t.0),
        Some(980)
    );
    // the outcome rule's first-war-day offer: the army whose own front faces fortified 28 from
    // 978 holds; unfortified it attacks; the Belgian front is offered as before
    assert!(fortified_hold(&wars, &graph(5), 28, &[978]).is_some());
    assert!(fortified_hold(&wars, &graph(0), 28, &[978]).is_none());
    assert!(fortified_hold(&wars, &graph(5), 980, &[42, 51]).is_none());
}
