//! Volunteers and the attaché as a standing opportunity rule (plan key `volunteers`; engineer 118).
//!
//! The plan's rows name the war to help (`target`), the army sent (formations not needed by an operation inside the
//! recall lock) and the window as predicates (`when` to send, `until` to recall: the strategist computes the dates from
//! the defines with scripts/hoi4facts/volunteers.py: send no later than the first own war minus the arrival recall lock
//! and the transfer days, recall from the first own war minus the army's recall days and a margin). The rule never reads a war the player could not see: it presses the diplomacy
//! view's own action through `hoi4_diplomacy_act` (send_volunteers, recall_volunteers, send_attache) and the game's own legality answers (a war not started, the cap, the
//! divisions-required floor, an ideology gate and the recall lock all refuse with nothing posted). Weekly retries; the
//! rule sets decide (`volunteers`, `attaches`: allowed in FAIR on the agent's own initiative, owner 28 Nov).
use serde_json::{json, Value};

use super::{list, text, GameHour, State, Tools, DAY};
use crate::error::Result;

/// How long to wait before pressing again after an error code from the tool: a refusal by the game is retried next
/// week (the war may start, the lock may end); a missing family or route waits a month (the run's backend decides).
pub(super) fn retry_after(code: &str) -> GameHour {
    match code {
        "volunteers_unvalidated" | "in_process_unavailable" | "unknown_tool" => 30 * DAY,
        _ => 7 * DAY,
    }
}

const SENT: &str = "volunteers_sent";
const DONE: &str = "volunteers_done";
const FOREVER: GameHour = 1_000_000 * DAY;

/// The lane step (plan_affairs LANES `volunteers`): the plan's rows.
pub(super) fn volunteers_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !plan["volunteers"].is_array() {
        return Ok(None);
    }
    rows_step(state, tools, plan, lease, now)
}

/// The plan family's row form: `volunteers: [{"id","target","kind":"land"|"air"|"attache","army"?,"side"?,"when"?,"until"?}]`.
/// A land row sends `army` to `target` while `when` holds and `until` does not, once, and recalls it once `until`
/// holds; an attache row sends the attaché once `when` holds; an air row is a rebase (hoi4_air_rebase), not this rule:
/// it is noted. Each row is done once per `id`; refusals by the game wait a week.
///
/// engineer 145: `side` (optional: "ours", an ideology key of common/ideologies, or a list of them in preference)
/// names the side of `target`'s civil war the row helps, resolved from the game: `target` itself or a country created
/// in the game (written `?<index>`) at war with it, whose ruling ideology comes first in the list ("ours" = the
/// player's own); a tie goes to the side with more states. In 1.20.1 with La Resistance the original SPR is the
/// Nationalists (ruling party neutrality) and the Republic a created country, so a plan names the Republic only this
/// way. The side found when the row is first sent stays for its recall. A land send goes one group per call (the
/// game's cap): the rest the receipt names go in the next calls; the recall names the divisions that left. An attaché
/// the receiver's AI refuses for its opinion of us (`opinion_gate` in the refusal, the threshold from the game's
/// defines) first improves relations with it (hoi4_diplomacy_act improve_relations) and asks again weekly; the
/// improvement started for it is stopped once the attaché is accepted.
fn rows_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if state.skipped(now, "volunteers", "x") {
        return Ok(None);
    }
    state.skip(now, "volunteers", "x", DAY);
    let rules = crate::fair_guard::Run::from_plan(plan);
    let mut notes = Vec::new();
    let mut world: Option<Value> = None;
    for row in list(plan, "volunteers") {
        let id = text(&row["id"]).to_string();
        let base = text(&row["target"]).to_string();
        let kind = text(&row["kind"]);
        if id.is_empty() || base.is_empty() || state.skipped(now, DONE, &id) {
            continue;
        }
        let holds = |state: &mut State, p: &Value| {
            p.is_null() || super::judge(state, tools, p, now) == crate::plan_predicate::Truth::True
        };
        let ended = !row["until"].is_null() && holds(state, &row["until"]);
        let sent = state.skipped(now, SENT, &id);
        if kind == "air" {
            notes.push(format!(
                "{id}: air volunteers are a rebase of wings to {base}'s air base (hoi4_air_rebase)"
            ));
            continue;
        }
        if !matches!(kind, "land" | "attache") || state.skipped(now, "volunteers_try", &id) {
            continue;
        }
        // the side helped: fixed once sent, else resolved from the game's countries now
        let tag = match state.manage.volunteer_side.get(&id) {
            Some(t) => t.clone(),
            None if row["side"].is_null() => base.clone(),
            None => {
                if world.is_none() {
                    world = Some(countries(tools));
                }
                let prefs = side_prefs(&row["side"]);
                match pick_side(&base, &prefs, world.as_ref().unwrap_or(&Value::Null)) {
                    Some(t) => t,
                    None => {
                        notes.push(format!(
                            "{id}: no side of {base}'s civil war rules by {} yet",
                            prefs.join("/")
                        ));
                        continue;
                    }
                }
            }
        };
        let (key, args) = match kind {
            "land" => {
                let army = text(&row["army"]).to_string();
                if army.is_empty() {
                    notes.push(format!(
                        "{id}: a land row needs `army` (the hoi4_armies name)"
                    ));
                    continue;
                }
                if !rules.allows("volunteers") {
                    continue;
                }
                let rest = state
                    .manage
                    .volunteer_rest
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                let sent_ids = state
                    .manage
                    .volunteer_sent
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                if sent && ended {
                    // the volunteers stand in the receiver's list, in no army of ours: named by id
                    if sent_ids.is_empty() {
                        ("recall_volunteers", json!({"army": army}))
                    } else {
                        ("recall_volunteers", json!({"division_ids": sent_ids}))
                    }
                } else if sent && !ended && !rest.is_empty() {
                    (
                        "send_volunteers",
                        json!({"army": army, "division_ids": rest}),
                    )
                } else if !sent && !ended && holds(state, &row["when"]) {
                    ("send_volunteers", json!({"army": army}))
                } else {
                    continue;
                }
            }
            _ => {
                if sent || ended || !rules.allows("attaches") || !holds(state, &row["when"]) {
                    continue;
                }
                ("send_attache", json!({}))
            }
        };
        let mut args = args;
        args["action"] = json!(key);
        args["country"] = json!(tag);
        args["request_id"] = json!(format!("vol-{key}-{id}-{now}"));
        args["lease_token"] = json!(lease);
        let reply = tools.call("hoi4_diplomacy_act", &args);
        // a recall posted by the module has no read-back yet (volunteers abroad): unconfirmed is its answer
        let reply = match reply {
            Err(e) if key == "recall_volunteers" && e.code == "action_unconfirmed" => Ok(json!({})),
            other => other,
        };
        match reply {
            Ok(body) => {
                let detail = &body["receipt"]["detail"];
                if !row["side"].is_null() {
                    state.manage.volunteer_side.insert(id.clone(), tag.clone());
                }
                match key {
                    "recall_volunteers" => {
                        state.skip(now, DONE, &id, FOREVER);
                        state.manage.volunteer_rest.remove(&id);
                    }
                    "send_attache" => {
                        state.skip(now, DONE, &id, FOREVER);
                        // only an improvement this rule started is stopped ("~TAG": one that ran already)
                        state.manage.attache_improving.remove(&format!("~{tag}"));
                        if state.manage.attache_improving.remove(&tag) {
                            stop_improving(tools, &tag, lease, now);
                        }
                    }
                    _ => {
                        let mut gone = state
                            .manage
                            .volunteer_sent
                            .get(&id)
                            .cloned()
                            .unwrap_or_default();
                        gone.extend(strs(&detail["sent"]));
                        state.manage.volunteer_sent.insert(id.clone(), gone);
                        let rest = strs(&detail["not_sent"]);
                        if rest.is_empty() {
                            state.manage.volunteer_rest.remove(&id);
                        } else {
                            state.manage.volunteer_rest.insert(id.clone(), rest);
                        }
                    }
                }
                state.skip(now, SENT, &id, FOREVER);
                super::plan_manage::note(state, "volunteers", format!("{key} {id} -> {tag}"));
                return Ok(Some(format!("volunteers: {key} {id} to {tag}")));
            }
            Err(e) => {
                // the rest of a send the cap no longer takes: the game's check said so, the send is over
                if key == "send_volunteers" && sent && e.code == "refused_by_game" {
                    state.manage.volunteer_rest.remove(&id);
                    notes.push(format!(
                        "{id}: the rest stays home (the game's cap is full)"
                    ));
                    continue;
                }
                state.skip(now, "volunteers_try", &id, retry_after(e.code));
                if key == "send_attache"
                    && e.code == "ai_would_refuse"
                    && e.message.contains("opinion_gate")
                    && !state.manage.attache_improving.contains(&tag)
                    && !state.manage.attache_improving.contains(&format!("~{tag}"))
                {
                    match improve_relations(tools, &tag, lease, now) {
                        Ok(()) => {
                            state.manage.attache_improving.insert(tag.clone());
                            let why = gate_text(&e.message);
                            super::plan_manage::note(
                                state,
                                "volunteers",
                                format!("{id}: improving relations with {tag} first ({why})"),
                            );
                            return Ok(Some(format!(
                                "volunteers: improve_relations with {tag} for the attaché {id}"
                            )));
                        }
                        Err(e2) if e2.code == "nothing_to_change" => {
                            // relations with it improve already (another rule or the player): not ours to stop
                            state.manage.attache_improving.insert(format!("~{tag}"));
                        }
                        Err(e2) => notes.push(format!(
                            "{id}: improve_relations with {tag}: {} ({})",
                            e2.code, e2.message
                        )),
                    }
                }
                notes.push(format!("{key} {id}: {} ({})", e.code, e.message));
            }
        }
    }
    if !notes.is_empty() {
        super::plan_manage::note(state, "volunteers", notes.join("; "));
    }
    Ok(None)
}

/// The strings of a JSON array (missing or not an array: none).
fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The `opinion_gate ...` sentence of an attaché refusal (the threshold from the game's defines), for the note.
fn gate_text(message: &str) -> &str {
    message
        .find("opinion_gate")
        .map_or("", |i| &message[i..])
        .split(';')
        .next()
        .unwrap_or("")
}

/// The countries the player's diplomacy shows, with ideology and wars (hoi4_diplomacy_countries, every page).
fn countries(tools: &dyn Tools) -> Value {
    let mut all = Vec::new();
    for page in 0..5 {
        let Ok(r) = tools.call(
            "hoi4_diplomacy_countries",
            &json!({"limit": 200, "offset": page * 200}),
        ) else {
            break;
        };
        let rows = list(&r, "countries");
        let n = rows.len();
        all.extend(rows.iter().cloned());
        if n < 200 || all.len() as u64 >= r["total_matching"].as_u64().unwrap_or(0) {
            break;
        }
    }
    json!({ "countries": all })
}

/// The ideologies a row's `side` prefers, in order ("ours" stays a word: [`pick_side`] reads the player's).
fn side_prefs(side: &Value) -> Vec<String> {
    match side {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// The side of `base`'s civil war a row helps: `base` itself or a country created in the game (`?<index>`) at war
/// with it, whose ruling ideology comes first in `prefs` ("ours" = the player's ruling ideology); a tie goes to the
/// one with more states. None while no side rules by any of them (the war not begun, or ideologies unread).
pub(super) fn pick_side(base: &str, prefs: &[String], world: &Value) -> Option<String> {
    let rows = list(world, "countries");
    let ours = rows
        .iter()
        .find(|c| c["is_player"].as_bool() == Some(true))
        .and_then(|c| c["ideology"].as_str())
        .map(str::to_string);
    let at_war_with_base = |c: &Value| {
        c["at_war_with"]
            .as_array()
            .is_some_and(|w| w.iter().any(|t| t.as_str() == Some(base)))
    };
    let sides: Vec<&Value> = rows
        .iter()
        .filter(|c| {
            let tag = text(&c["tag"]);
            tag == base || (tag.starts_with('?') && at_war_with_base(c))
        })
        .collect();
    for pref in prefs {
        let want = if pref == "ours" {
            match &ours {
                Some(o) => o.as_str(),
                None => continue,
            }
        } else {
            pref.as_str()
        };
        if let Some(best) = sides
            .iter()
            .filter(|c| c["ideology"].as_str() == Some(want))
            .max_by_key(|c| c["states"].as_i64().unwrap_or(0))
        {
            return Some(text(&best["tag"]).to_string());
        }
    }
    None
}

/// Improve relations with a country through the diplomacy tool (the player's own action; it costs the game's
/// political power, BASE_IMPROVE_RELATION_COST, and its upkeep).
fn improve_relations(tools: &dyn Tools, tag: &str, lease: &str, now: GameHour) -> Result<()> {
    tools
        .call(
            "hoi4_diplomacy_act",
            &json!({"action": "improve_relations", "country": tag,
                "request_id": format!("vol-improve-{tag}-{now}"), "lease_token": lease}),
        )
        .map(|_| ())
}

/// Stop the relations improvement the attaché rule started (its upkeep is political power each day).
fn stop_improving(tools: &dyn Tools, tag: &str, lease: &str, now: GameHour) {
    let _ = tools.call(
        "hoi4_diplomacy_act",
        &json!({"action": "stop_improving_relations", "country": tag,
            "request_id": format!("vol-stopimprove-{tag}-{now}"), "lease_token": lease}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(std::cell::RefCell<Vec<Value>>);
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_diplomacy_act" {
                self.0.borrow_mut().push(args.clone());
                return Ok(json!({"receipt": {"status": "Unobservable"}}));
            }
            Ok(json!({}))
        }
    }

    #[test]
    fn plan_rows_send_then_recall_through_the_diplomacy_tool() {
        let plan = json!({"volunteers": [
            {"id": "vol_spain", "target": "SPD", "kind": "land", "army": "Legion Condor",
                "until": "date >= 1939.4.1", "why": "x"},
            {"id": "att_spain", "target": "SPD", "kind": "attache", "why": "x"},
            {"id": "vol_air", "target": "SPD", "kind": "air", "why": "x"}]});
        let tools = Fake(std::cell::RefCell::new(Vec::new()));
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.9.1").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: send_volunteers vol_spain to SPD")
        );
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0 + DAY + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: send_attache att_spain to SPD")
        );
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + 2 * DAY + 2).unwrap(),
            None
        );
        let t1 = crate::plan_predicate::date_hour("1939.4.2").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: recall_volunteers vol_spain to SPD")
        );
        let sent = tools.0.borrow();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0]["action"], "send_volunteers");
        assert_eq!(sent[0]["army"], "Legion Condor");
        assert_eq!(sent[0]["country"], "SPD");
        assert_eq!(sent[1]["action"], "send_attache");
        assert_eq!(sent[2]["action"], "recall_volunteers");
        drop(sent);
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t1 + 2 * DAY + 2).unwrap(),
            None
        );
        assert!(super::super::plan_manage::note_of(&state, "volunteers")
            .is_some_and(|n| n.contains("hoi4_air_rebase")));
    }

    /// How the fake answers one diplomacy call.
    type Answer = Box<dyn Fn(&Value) -> Result<Value>>;

    /// engineer 145: a scripted fake: diplomacy calls are recorded and answered by `answer`; countries by `world`.
    struct Script {
        calls: std::cell::RefCell<Vec<Value>>,
        world: Value,
        answer: Answer,
    }
    impl Tools for Script {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            match name {
                "hoi4_diplomacy_countries" => Ok(self.world.clone()),
                "hoi4_diplomacy_act" => {
                    self.calls.borrow_mut().push(args.clone());
                    (self.answer)(args)
                }
                _ => Ok(json!({})),
            }
        }
    }

    fn spain_at_war() -> Value {
        json!({"total_matching": 4, "countries": [
            {"tag": "GER", "is_player": true, "ideology": "fascism", "states": 30, "at_war_with": []},
            {"tag": "SPR", "ideology": "neutrality", "states": 16, "at_war_with": ["?440"]},
            {"tag": "?440", "ideology": "democratic", "states": 10, "at_war_with": ["SPR"]},
            {"tag": "SOV", "ideology": "communism", "states": 80, "at_war_with": []}]})
    }

    #[test]
    fn the_side_of_a_civil_war_is_resolved_from_the_rulers_ideology() {
        let w = spain_at_war();
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // 1.20.1 with La Resistance: the original SPR is the Nationalists (neutrality), the Republic a created country
        assert_eq!(
            pick_side("SPR", &p(&["fascism", "neutrality"]), &w).as_deref(),
            Some("SPR")
        );
        assert_eq!(
            pick_side("SPR", &p(&["communism", "democratic"]), &w).as_deref(),
            Some("?440")
        );
        // no side rules by our own ideology (fascism): none
        assert_eq!(pick_side("SPR", &p(&["ours"]), &w), None);
        // before the war only the original country stands: its ruler decides
        let before = json!({"countries": [{"tag": "GER", "is_player": true, "ideology": "fascism"},
            {"tag": "SPR", "ideology": "democratic", "states": 26, "at_war_with": []}]});
        assert_eq!(
            pick_side("SPR", &p(&["democratic"]), &before).as_deref(),
            Some("SPR")
        );
        assert_eq!(pick_side("SPR", &p(&["neutrality"]), &before), None);
        // a created country at war with someone else is no side of this war
        let other = json!({"countries": [{"tag": "?441", "ideology": "fascism", "states": 3, "at_war_with": ["CHI"]},
            {"tag": "SPR", "ideology": "democratic", "states": 26, "at_war_with": []}]});
        assert_eq!(pick_side("SPR", &p(&["fascism"]), &other), None);
    }

    #[test]
    fn a_republican_volunteer_row_goes_to_the_created_country_in_groups_and_recalls_by_id() {
        let tools = Script {
            calls: Default::default(),
            world: spain_at_war(),
            answer: Box::new(
                |a: &Value| match (text(&a["action"]), a.get("division_ids")) {
                    ("send_volunteers", None) => Ok(json!({"receipt": {"status": "Diverged",
                    "detail": {"sent": ["33:e", "33:f"], "not_sent": ["33:10"]}}})),
                    ("send_volunteers", Some(_)) => {
                        Err(crate::error::Error::new("refused_by_game", "cap"))
                    }
                    ("recall_volunteers", _) => Err(crate::error::Error::new(
                        "action_unconfirmed",
                        "no read-back",
                    )),
                    _ => Ok(json!({"receipt": {"status": "Verified"}})),
                },
            ),
        };
        let plan = json!({"volunteers": [{"id": "rep", "target": "SPR", "side": ["communism", "democratic"],
            "kind": "land", "army": "Volunteers", "until": "date >= 1938.1.1", "why": "x"}]});
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.9.1").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: send_volunteers rep to ?440")
        );
        // the rest the receipt named goes next, by id; the cap refuses it and the send is over
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + DAY + 1).unwrap(),
            None
        );
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + 2 * DAY + 2).unwrap(),
            None
        );
        let t1 = crate::plan_predicate::date_hour("1938.1.2").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: recall_volunteers rep to ?440")
        );
        let calls = tools.calls.borrow();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(calls[1]["division_ids"], json!(["33:10"]));
        assert_eq!(calls[1]["army"], "Volunteers");
        assert_eq!(calls[2]["action"], "recall_volunteers");
        assert_eq!(calls[2]["country"], "?440");
        assert_eq!(calls[2]["division_ids"], json!(["33:e", "33:f"]));
        assert!(calls[2].get("army").is_none());
    }

    #[test]
    fn an_attache_refused_for_the_opinion_improves_relations_first_and_stops_after() {
        let accept = std::rc::Rc::new(std::cell::Cell::new(false));
        let a2 = accept.clone();
        let tools = Script {
            calls: Default::default(),
            world: spain_at_war(),
            answer: Box::new(move |a: &Value| {
                match text(&a["action"]) {
                "send_attache" if !a2.get() => Err(crate::error::Error::new("ai_would_refuse",
                    "the receiver's AI would refuse: acceptance -50; nothing was sent; opinion_gate 20: the receiver's opinion of us is under 20 (NAI.DIPLOMACY_ACCEPT_ATTACHE_OPINION_TRASHHOLD; below it its AI adds -100); improving relations raises it")),
                _ => Ok(json!({"receipt": {"status": "Verified"}})),
            }
            }),
        };
        let plan = json!({"volunteers": [{"id": "att", "target": "SPR", "side": ["fascism", "neutrality"],
            "kind": "attache", "why": "x"}]});
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: improve_relations with SPR for the attaché att")
        );
        assert!(super::super::plan_manage::note_of(&state, "volunteers")
            .is_some_and(|n| n.contains("opinion_gate 20")));
        // asked again a week later; refused again, the improvement is not started twice
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + 7 * DAY + 1).unwrap(),
            None
        );
        accept.set(true);
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0 + 14 * DAY + 2).unwrap();
        assert_eq!(out.as_deref(), Some("volunteers: send_attache att to SPR"));
        let acts: Vec<String> = tools
            .calls
            .borrow()
            .iter()
            .map(|c| text(&c["action"]).to_string())
            .collect();
        assert_eq!(
            acts,
            [
                "send_attache",
                "improve_relations",
                "send_attache",
                "send_attache",
                "stop_improving_relations"
            ]
        );
    }

    #[test]
    fn refusals_retry_weekly_and_a_missing_route_monthly() {
        assert_eq!(retry_after("refused_by_game"), 7 * DAY);
        assert_eq!(retry_after("volunteers_unvalidated"), 30 * DAY);
    }
}
