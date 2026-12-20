//! The route check of a dated declaration (plan_affairs_route.rs): a late focus turns to a
//! justification started at its computed lead, an obsolete controlled state is dropped with a
//! row, and nothing declares before the planned day.

use super::*;
use crate::error::Error;
use std::cell::RefCell;

/// Reads answer by tool name; actions (with a request id) are Verified.
struct Fake {
    calls: RefCell<Vec<(String, Value)>>,
    replies: RefCell<HashMap<String, Value>>,
    /// form ("view": war_goal names, "module": war_goal_key) -> the refusal code it gets
    refuse: RefCell<HashMap<String, &'static str>>,
}
impl Tools for Fake {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        if args.get("request_id").is_some() {
            let form = if args.get("war_goal_key").is_some() {
                "module"
            } else {
                "view"
            };
            if let Some(code) = self.refuse.borrow().get(form) {
                return Err(Error::new(code, "refused by the fake"));
            }
            return Ok(json!({"receipt": {"status": "Verified"}}));
        }
        // the tool opens the diplomacy view with input: it refuses a call without the lease
        // (20 previews refused "lease_token must be a string")
        if name == "hoi4_diplomacy" && !args.get("lease_token").is_some_and(Value::is_string) {
            return Err(Error::new(
                "invalid_arguments",
                "lease_token must be a string",
            ));
        }
        if name == "hoi4_states" && args.get("query").is_some_and(|q| !q.is_string()) {
            return Err(Error::new("invalid_arguments", "query must be a string"));
        }
        // a preview of an action's dialog answers from its own reply
        if name == "hoi4_diplomacy" && args.get("action").is_some() {
            let goal = text(&args["war_goal"]).to_string();
            let states: Vec<String> = strings(args, "states");
            let replies = self.replies.borrow();
            let specific = format!("hoi4_diplomacy preview {goal} {}", states.join(","));
            let typed = format!("hoi4_diplomacy preview {goal}");
            return Ok([
                specific.trim().to_string(),
                typed.trim().to_string(),
                "hoi4_diplomacy preview".to_string(),
            ]
            .iter()
            .find_map(|k| replies.get(k).cloned())
            .unwrap_or_else(|| json!({})));
        }
        Ok(self
            .replies
            .borrow()
            .get(name)
            .cloned()
            .unwrap_or_else(|| json!({})))
    }
}
fn fake(replies: Vec<(&str, Value)>) -> Fake {
    Fake {
        calls: RefCell::new(Vec::new()),
        refuse: RefCell::new(HashMap::new()),
        replies: RefCell::new(
            replies
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        ),
    }
}
fn acts(f: &Fake) -> Vec<Value> {
    f.calls
        .borrow()
        .iter()
        .filter(|(_, a)| a.get("request_id").is_some())
        .map(|(_, a)| a.clone())
        .collect()
}
fn at(d: &str) -> GameHour {
    crate::plan_predicate::date_hour(d).unwrap()
}
fn peace() -> Value {
    json!({"wars": {"enemies": []}, "own_war_goals": [], "wargoal_expire_days": {"take_state": 60}})
}

/// The focus chain needs 200 days with 92 left: the route turns to justification at once (a row
/// with its inputs), and the justification itself starts at the plan's lead (40 days before the
/// war day), on the state the plan aims at, never earlier; no declaration is sent.
#[test]
fn a_focus_that_cannot_finish_in_time_turns_to_justification_at_its_lead() {
    let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL",
        "justify_days": 40, "latest": "1939.10.31",
        "when": {"all": ["date >= 1939.9.1", "focus_completed:F_danzig", "wargoal_against:POL"]}}],
        "vp_targets": [{"state": 86}]});
    let tools = fake(vec![
        ("hoi4_overview", json!({"player": "GER"})),
        (
            "hoi4_focus_available",
            json!({"focuses": [{"focus": "F_danzig", "chain_days": 200.0}]}),
        ),
        ("hoi4_diplomacy_state", peace()),
        (
            "hoi4_states",
            json!({"states": [{"state_id": 85, "owner": "POL", "victory_points": [{"value": 1}]},
            {"state_id": 86, "owner": "POL", "victory_points": [{"value": 10}]}]}),
        ),
    ]);
    let row = &plan["diplomacy"][0];
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.6.1")).unwrap();
    let changed: Vec<&Value> = rows
        .iter()
        .filter(|r| r["kind"] == "route_changed")
        .collect();
    assert_eq!(changed.len(), 1, "{rows:?}");
    assert_eq!(changed[0]["route"], "justify_war_goal");
    assert_eq!(
        changed[0]["inputs"]["focus_chain_days"][0]["chain_days"],
        200.0
    );
    assert_eq!(changed[0]["inputs"]["justify_days"], 40);
    assert!(
        acts(&tools).is_empty(),
        "the justification waits for its lead: {:?}",
        acts(&tools)
    );
    // the declaration is now judged without its focus atom: date and goal stay
    let when = row_when(&state, row);
    assert_eq!(
        when,
        json!({"all": ["date >= 1939.9.1", "wargoal_against:POL"]})
    );
    // one day before the lead: still nothing
    let lead = at("1939.9.1") - 40 * DAY;
    declaration_route(&mut state, &tools, "l", &plan, row, lead - DAY).unwrap();
    assert!(acts(&tools).is_empty());
    // at the lead: justified once, on the state the plan aims at
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, lead).unwrap();
    let sent = acts(&tools);
    assert_eq!(sent.len(), 1, "{rows:?}");
    assert_eq!(sent[0]["action"], "justify_war_goal");
    assert_eq!(sent[0]["war_goal_key"], "take_state");
    assert_eq!(sent[0]["state_ids"], json!([86]));
    assert_eq!(rows[0]["inputs"]["start_source"], "plan justify_days");
    declaration_route(&mut state, &tools, "l", &plan, row, lead + DAY).unwrap();
    assert_eq!(acts(&tools).len(), 1, "once");
    assert!(acts(&tools).iter().all(|a| a["action"] != "declare_war"));
}

/// A focus that finishes in time keeps its route; with no plan lead the goal's life from
/// common/wargoals bounds the start (it cannot lapse before the war day).
#[test]
fn a_focus_in_time_keeps_its_route_and_the_goal_life_bounds_the_start() {
    let plan = json!({"diplomacy": [{"id": "d", "action": "declare", "target": "POL",
        "when": {"all": ["date >= 1939.9.1", "focus_completed:F"]}}]});
    let tools = fake(vec![
        ("hoi4_overview", json!({"player": "GER"})),
        (
            "hoi4_focus_available",
            json!({"focuses": [{"focus": "F", "chain_days": 30.0}]}),
        ),
        ("hoi4_diplomacy_state", peace()),
        (
            "hoi4_states",
            json!({"states": [{"state_id": 85, "owner": "POL"}]}),
        ),
    ]);
    let row = &plan["diplomacy"][0];
    let mut state = State::default();
    assert!(
        declaration_route(&mut state, &tools, "l", &plan, row, at("1939.6.1"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(row_when(&state, row), row["when"]);
    // the chain slipped: 120 days needed with 70 left; the start is 60 days (the goal's life) out
    tools.replies.borrow_mut().insert(
        "hoi4_focus_available".into(),
        json!({"focuses": [{"focus": "F", "chain_days": 120.0}]}),
    );
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.6.23")).unwrap();
    assert!(
        rows.iter().any(|r| r["route"] == "justify_war_goal"),
        "{rows:?}"
    );
    assert!(acts(&tools).is_empty());
    let start = at("1939.9.1") - 60 * DAY;
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, start).unwrap();
    assert_eq!(acts(&tools).len(), 1, "{rows:?}");
    assert_eq!(rows[0]["inputs"]["start_source"], "common/wargoals expire");
}

/// The v1203 war36 bed: controls_state:188 (an "own soil" guard written from a later save) is
/// held by a country we are at peace with and no plan row gives it: named obsolete in a row and
/// dropped for this declaration; the date stays, so nothing fires before the planned day.
#[test]
fn an_obsolete_controlled_state_is_dropped_with_a_row_and_the_date_stays() {
    let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL",
        "when": {"all": [{"all": ["date >= 1939.9.1", "wargoal_against:POL"]},
            {"all": ["controls_state:64", "controls_state:188"]}]}}]});
    let tools = fake(vec![
        ("hoi4_overview", json!({"player": "GER"})),
        ("hoi4_diplomacy_state", peace()),
        (
            "hoi4_states",
            json!({"states": [{"state_id": 64, "owner": "GER", "controller": "GER"},
            {"state_id": 188, "owner": "LIT", "controller": "LIT"}]}),
        ),
    ]);
    let row = &plan["diplomacy"][0];
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.1")).unwrap();
    let dropped: Vec<&Value> = rows
        .iter()
        .filter(|r| r["route"] == "drop_obsolete")
        .collect();
    assert_eq!(dropped.len(), 1, "{rows:?}");
    assert_eq!(dropped[0]["atom"], "controls_state:188");
    assert_eq!(dropped[0]["inputs"]["holder"], "LIT");
    assert_eq!(dropped[0]["inputs"]["game_requires"], false);
    let when = row_when(&state, row);
    assert_eq!(
        when,
        json!({"all": [{"all": ["date >= 1939.9.1", "wargoal_against:POL"]},
        {"all": ["controls_state:64"]}]})
    );
    // the date atom still holds the row back: the gate is not met before the planned day
    assert!(gate(&mut state, &tools, &when, at("1939.8.31")).is_some());
    assert!(acts(&tools).is_empty());
}

/// A state a planned operation takes (its holder is an enemy of another plan row) is no
/// obsolete guard; a holder at war with us is not either; nothing is dropped.
#[test]
fn a_state_a_planned_step_gives_is_kept() {
    let plan = json!({"diplomacy": [{"id": "d", "action": "declare", "target": "POL",
        "when": {"all": ["date >= 1939.9.1", "controls_state:188"]}}],
        "operations": [{"id": "op_memel", "enemies": ["LIT"]}]});
    let tools = fake(vec![
        ("hoi4_overview", json!({"player": "GER"})),
        ("hoi4_diplomacy_state", peace()),
        (
            "hoi4_states",
            json!({"states": [{"state_id": 188, "owner": "LIT", "controller": "LIT"}]}),
        ),
    ]);
    let row = &plan["diplomacy"][0];
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.1")).unwrap();
    assert!(rows.is_empty(), "{rows:?}");
    assert_eq!(row_when(&state, row), row["when"]);
}

/// A focus the reader does not time (not on the tree's available list yet) is UNKNOWN: no route
/// change while the war day is far; at the justification's start it counts against waiting, the
/// route changes and the goal is justified in the same pass, named in the row.
#[test]
fn an_untimed_focus_turns_to_justification_at_the_start_not_before() {
    let plan = json!({"diplomacy": [{"id": "d", "action": "declare", "target": "POL",
        "when": {"all": ["date >= 1939.9.1", "focus_completed:F"]}}]});
    let tools = fake(vec![
        ("hoi4_overview", json!({"player": "GER"})),
        ("hoi4_focus_available", json!({"focuses": []})),
        ("hoi4_diplomacy_state", peace()),
        (
            "hoi4_states",
            json!({"states": [{"state_id": 85, "owner": "POL"}]}),
        ),
    ]);
    let row = &plan["diplomacy"][0];
    let mut state = State::default();
    assert!(
        declaration_route(&mut state, &tools, "l", &plan, row, at("1938.6.1"))
            .unwrap()
            .is_empty()
    );
    let start = at("1939.9.1") - 60 * DAY;
    assert!(
        declaration_route(&mut state, &tools, "l", &plan, row, start - DAY)
            .unwrap()
            .is_empty()
    );
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, start).unwrap();
    assert_eq!(rows[0]["inputs"]["unknown"], json!(["F"]), "{rows:?}");
    assert_eq!(acts(&tools).len(), 1, "{rows:?}");
    assert_eq!(acts(&tools)[0]["state_ids"], json!([85]));
}

/// The game's tags and names (bed v1203 route 3663bca2: every key-form order was refused
/// in_process_unavailable and the war never came).
fn named() -> Value {
    json!({"player": {"tag": "GER"}, "wars": {"enemies": []}, "own_war_goals": [],
        "wargoal_expire_days": {"take_state": 60}, "wargoal_names": {"take_state": "Conquer"},
        "capitals": {"POL": 10}})
}
fn pol_states() -> Value {
    json!({"states": [{"state_id": 10, "name": "Warsaw", "owner": "POL",
        "victory_points": [{"victory_points": 25.0}]},
        {"state_id": 85, "name": "Danzig", "owner": "POL", "victory_points": [{"victory_points": 1.0}]}]})
}
fn late_focus_plan() -> Value {
    json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL",
        "when": {"all": ["date >= 1939.9.1", "focus_completed:F", "wargoal_against:POL"]}}]})
}
fn late_focus_tools() -> Fake {
    fake(vec![
        ("hoi4_overview", json!({"player": "GER"})),
        (
            "hoi4_focus_available",
            json!({"focuses": [{"focus": "F", "chain_days": 175.0}]}),
        ),
        ("hoi4_diplomacy_state", named()),
        ("hoi4_states", pol_states()),
        ("hoi4_diplomacy", running_view()),
    ])
}
/// The diplomacy view toward POL while a justification runs (its Cancel Justification row).
fn running_view() -> Value {
    json!({"country": "POL", "actions": [{"action": "Cancel Justification", "key": "cancel_war_goal", "enabled": true}]})
}
/// The view with the justify row and nothing running.
fn idle_view() -> Value {
    json!({"country": "POL", "actions": [{"action": "Justify War goal", "key": "justify_war_goal", "enabled": true}]})
}
fn dialog(text: &str, send: bool) -> Value {
    json!({"previewed": true, "dialog_info": {"texts": {"description": text}, "send_enabled": send,
        "war_goal_types": ["Conquer"], "states_offered": ["Warsaw"]}})
}

/// (1) the form the tool takes today: the view's dialog by the goal's display name and the
/// state's name, both from the game's reads; one order, accepted, read back.
#[test]
fn the_justification_goes_by_display_name_and_state_name() {
    let plan = late_focus_plan();
    let tools = late_focus_tools();
    let mut state = State::default();
    let rows = declaration_route(
        &mut state,
        &tools,
        "l",
        &plan,
        &plan["diplomacy"][0],
        at("1939.8.5"),
    )
    .unwrap();
    let sent = acts(&tools);
    assert_eq!(sent.len(), 1, "{rows:?}");
    assert_eq!(
        (sent[0]["war_goal"].as_str(), &sent[0]["states"]),
        (Some("Conquer"), &json!(["Warsaw"]))
    );
    let r = rows
        .iter()
        .find(|r| r["route"] == "justify_war_goal" && r["inputs"]["forms"].is_array())
        .unwrap();
    assert_eq!(r["kind"], "route_changed");
    assert_eq!(r["running"], true, "read back from the game's view: {r}");
    assert!(
        r["why"]
            .as_str()
            .unwrap()
            .contains("first day the goal stands"),
        "{r}"
    );
}

/// (2) a refusal of the form is no game fact: the other form goes in the same pass; a game
/// refusal is not answered with another form.
#[test]
fn a_form_refusal_sends_the_other_form_and_a_game_refusal_does_not() {
    let plan = late_focus_plan();
    let tools = late_focus_tools();
    tools
        .refuse
        .borrow_mut()
        .insert("view".into(), "dialog_unsupported");
    let mut state = State::default();
    let rows = declaration_route(
        &mut state,
        &tools,
        "l",
        &plan,
        &plan["diplomacy"][0],
        at("1939.8.5"),
    )
    .unwrap();
    let sent = acts(&tools);
    assert_eq!(sent.len(), 2, "{rows:?}");
    assert_eq!(
        (sent[1]["war_goal_key"].as_str(), &sent[1]["state_ids"]),
        (Some("take_state"), &json!([10]))
    );
    assert!(rows.iter().any(|r| r["kind"] == "route_changed"
        && r["inputs"]["forms"]
            .as_array()
            .is_some_and(|f| f.len() == 2)));
    // the game says no: one order, blocked, tried again tomorrow
    let tools = late_focus_tools();
    tools
        .refuse
        .borrow_mut()
        .insert("view".into(), "action_disabled");
    let mut state = State::default();
    let rows = declaration_route(
        &mut state,
        &tools,
        "l",
        &plan,
        &plan["diplomacy"][0],
        at("1939.8.5"),
    )
    .unwrap();
    assert_eq!(acts(&tools).len(), 1, "{rows:?}");
    assert!(rows.iter().any(|r| r["kind"] == "route_blocked"));
}

/// (3) the goal stands only after the war day: one row with the days late; the war is not skipped.
#[test]
fn a_goal_that_stands_after_the_war_day_is_declared_late_with_a_row() {
    let plan = late_focus_plan();
    let tools = late_focus_tools();
    let mut state = State::default();
    let row = &plan["diplomacy"][0];
    declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.5")).unwrap();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.9.2")).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["justification_running"]
    );
    let mut ds = named();
    ds["own_war_goals"] =
        json!([{"attacker": {"tag": "GER"}, "target": {"tag": "POL"}, "type": "take_state"}]);
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_diplomacy_state".into(), ds);
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.9.6")).unwrap();
    let late: Vec<&Value> = rows
        .iter()
        .filter(|r| r["route"] == "declare_late")
        .collect();
    assert_eq!(late.len(), 1, "{rows:?}");
    assert_eq!(late[0]["days_late"], 5);
    // the lane's gate now holds: date and goal
    let when = row_when(&state, row);
    assert!(gate(&mut state, &tools, &when, at("1939.9.6")).is_none());
    assert!(
        declaration_route(&mut state, &tools, "l", &plan, row, at("1939.9.7"))
            .unwrap()
            .is_empty()
    );
}

/// (4) a day the target's states are not read: the pick of an earlier read, else the capital.
#[test]
fn no_states_read_takes_the_earlier_pick_else_the_capital() {
    let plan = late_focus_plan();
    let row = &plan["diplomacy"][0];
    // no read ever: the capital from history/countries, by id (its name unread: the module form)
    let tools = late_focus_tools();
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_states".into(), json!({}));
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.5")).unwrap();
    let sent = acts(&tools);
    assert_eq!(
        (sent.len(), &sent[0]["state_ids"]),
        (1, &json!([10])),
        "{rows:?}"
    );
    assert!(rows.iter().any(|r| r["inputs"]["state_from"]
        .as_str()
        .is_some_and(|s| s.contains("capital"))));
    // an earlier read's pick is kept for a day the read is empty
    let mut state = State::default();
    let p = super::pick_state(
        &mut state,
        &late_focus_tools(),
        &plan,
        Some(&named()),
        "POL",
        at("1939.8.4"),
    );
    assert_eq!(
        p.map(|(i, n, _)| (i, n)),
        Some((10, Some("Warsaw".to_string())))
    );
    let empty = fake(vec![("hoi4_states", json!({}))]);
    let p = super::pick_state(&mut state, &empty, &plan, None, "POL", at("1939.8.5"));
    assert_eq!(
        p,
        Some((10, Some("Warsaw".to_string()), "an earlier states read"))
    );
}

/// Bed v1203 route 7e4f4039: the view-form order was "Verified" but nothing ran and the lane
/// only waited. An order the view does not show running is a failed order: the other form goes
/// the same pass, and with no effect at all the day ends in a named route_blocked row; the next
/// day the lane decides again. A justification that stops running is re-decided the same day.
#[test]
fn an_order_without_effect_is_a_failed_order_and_the_lane_decides_again() {
    let plan = late_focus_plan();
    let row = &plan["diplomacy"][0];
    let tools = late_focus_tools();
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_diplomacy".into(), idle_view());
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.5")).unwrap();
    assert_eq!(acts(&tools).len(), 2, "both forms: {rows:?}");
    let b = rows
        .iter()
        .find(|r| r["kind"] == "route_blocked")
        .expect("a named failure");
    assert_eq!(b["inputs"]["forms"][0]["running"], false);
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.6")).unwrap();
    assert_eq!(
        acts(&tools).len(),
        4,
        "decided again the next day: {rows:?}"
    );
    // it runs from here on; then it stops with no goal: re-decided and sent the same day
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_diplomacy".into(), running_view());
    declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.7")).unwrap();
    assert_eq!(acts(&tools).len(), 5);
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.8")).unwrap();
    assert_eq!(rows[0]["kind"], "justification_running");
    assert_eq!(
        acts(&tools).len(),
        5,
        "a running justification is not resent"
    );
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_diplomacy".into(), idle_view());
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.9")).unwrap();
    assert!(
        rows.iter()
            .any(|r| r["why"].as_str().unwrap_or("").contains("not running")),
        "{rows:?}"
    );
    assert!(acts(&tools).len() > 5, "sent again the same day");
}

/// The game's own justification time from the justify dialog (145 days in the bed): the start is
/// the war day less those days; the running row names the end and the days late.
#[test]
fn the_dialogs_justification_time_sets_the_start_and_the_end() {
    let plan = late_focus_plan();
    let row = &plan["diplomacy"][0];
    let text = "War goal will cost you 29.00 Political Power and last 145 days";
    let tools = late_focus_tools();
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_diplomacy preview".into(), dialog(text, true));
    let mut state = State::default();
    // 1939.4.1: the focus (175 days) is late; the dialog says 145 days: the start is 1939.4.9
    declaration_route(&mut state, &tools, "l", &plan, row, at("1939.4.1")).unwrap();
    assert!(acts(&tools).is_empty());
    assert_eq!(super::jdays(&state, "dip:id:dip_declare_pol"), Some(145));
    let start = at("1939.9.1") - 145 * DAY;
    declaration_route(&mut state, &tools, "l", &plan, row, start - DAY).unwrap();
    assert!(acts(&tools).is_empty());
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, start).unwrap();
    assert_eq!(acts(&tools).len(), 1, "{rows:?}");
    let sent = rows.iter().find(|r| r["kind"] == "route_changed").unwrap();
    assert_eq!(sent["days_late"], 0);
    assert_eq!(sent["inputs"]["start_source"], "the game's justify dialog");
    // sent late (the bed's 08.05): the row says when it ends and how many days late
    let tools = late_focus_tools();
    tools
        .replies
        .borrow_mut()
        .insert("hoi4_diplomacy preview".into(), dialog(text, true));
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.5")).unwrap();
    let sent = rows
        .iter()
        .find(|r| r["kind"] == "route_changed" && r["inputs"]["forms"].is_array())
        .unwrap();
    assert_eq!(sent["days_late"], 145 - 27);
    assert!(
        sent["why"].as_str().unwrap().contains("never skipped"),
        "{sent}"
    );
}

/// The game will not let the justification go for want of political power: no order, a named
/// row with the cause, the planner told; the lane looks again the next day.
#[test]
fn political_power_short_is_named_and_the_lane_looks_again() {
    let plan = late_focus_plan();
    let row = &plan["diplomacy"][0];
    let tools = late_focus_tools();
    tools.replies.borrow_mut().insert(
        "hoi4_diplomacy preview".into(),
        dialog("Need 48 more Political Power", false),
    );
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.5")).unwrap();
    assert!(acts(&tools).is_empty());
    let b = rows
        .iter()
        .find(|r| r["kind"] == "route_blocked")
        .expect("a named row");
    assert_eq!(b["cause"], "political_power");
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.6")).unwrap();
    assert!(
        rows.iter().any(|r| r["cause"] == "political_power"),
        "again the next day: {rows:?}"
    );
}

/// THE BEST REASON: with a core state held by the target the dialog offers a
/// core goal beside Conquer; previewed, it stands sooner and is justified, the row naming both
/// candidates with their days and cost.
#[test]
fn a_core_goal_is_chosen_over_conquer_when_it_stands_sooner() {
    let plan = late_focus_plan();
    let row = &plan["diplomacy"][0];
    let tools = late_focus_tools();
    let mut ds = named();
    ds["wargoal_names"]["take_core_state"] = json!("Take core state");
    {
        let mut r = tools.replies.borrow_mut();
        r.insert("hoi4_diplomacy_state".into(), ds);
        let info = |types: Value, offered: Value, text: &str| {
            json!({"previewed": true, "dialog_info":
            {"war_goal_types": types, "states_offered": offered, "texts": {"description": text}, "send_enabled": true}})
        };
        r.insert(
            "hoi4_diplomacy preview".into(),
            info(json!(["Conquer", "Take core state"]), json!([]), ""),
        );
        r.insert(
            "hoi4_diplomacy preview Conquer".into(),
            info(json!([]), json!(["Warsaw", "Poznań"]), ""),
        );
        r.insert(
            "hoi4_diplomacy preview Conquer Warsaw".into(),
            info(
                json!([]),
                json!([]),
                "War goal will cost you 28.00 Political Power and last 140 days",
            ),
        );
        r.insert(
            "hoi4_diplomacy preview Take core state".into(),
            info(json!([]), json!(["Poznań"]), ""),
        );
        r.insert(
            "hoi4_diplomacy preview Take core state Poznań".into(),
            info(
                json!([]),
                json!([]),
                "War goal will cost you 15.00 Political Power and last 70 days",
            ),
        );
    }
    let mut state = State::default();
    let rows = declaration_route(&mut state, &tools, "l", &plan, row, at("1939.8.5")).unwrap();
    let choice = rows
        .iter()
        .find(|r| r["kind"] == "goal_choice")
        .expect("a choice row");
    assert_eq!(
        choice["candidates"].as_array().unwrap().len(),
        2,
        "{choice}"
    );
    assert_eq!(choice["pick"]["war_goal"], "Take core state");
    assert_eq!(choice["pick"]["days"], 70);
    let sent = acts(&tools);
    assert_eq!(sent.len(), 1, "{rows:?}");
    assert_eq!(
        (sent[0]["war_goal"].as_str(), &sent[0]["states"]),
        (Some("Take core state"), &json!(["Poznań"]))
    );
    assert_eq!(super::jdays(&state, "dip:id:dip_declare_pol"), Some(70));
}
