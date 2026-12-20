//! Volunteers to foreign wars as a game-state opportunity (the volunteers lane, plan key `volunteers`).
//!
//! The trigger is the game's own state, not a date: every war between other countries (the countries read:
//! `at_war_with`) whose host is not at war with us, not of our faction, while we are at war with nobody (the
//! game sends volunteers home itself when we go to war). The plan's land rows are the prior (their host, their
//! window and their templates come first). A plan with `volunteers` rows has chosen its wars (the player's
//! answers, among them which wars to stay out of, are folded into those rows); a plan with none leaves the
//! choice here: every host of our own ruling ideology is a candidate, larger wars first.
//!
//! The cap and the floor come from the game's defines (hoi4_defines): at most own divisions x
//! VOLUNTEERS_PER_COUNTRY_ARMY abroad, at least VOLUNTEERS_DIVISIONS_REQUIRED kept at home. What goes: the
//! divisions of the plan row's templates first, then mobile ones by their template's own read statistics
//! (speed above foot, then armour and hardness), never a division of an army an operation owns or that the
//! plan's layout gives a holding role (guard, cover, hold, defend), and every donor army keeps one division.
//! A send is the diplomacy view's own action with division ids from their home army (no army order: under
//! the hosted core the units lane owns detach and create, and a force raised by detaching was refused for
//! three and a half game years, chain36 fdf8a997 native.stderr:30717).
//!
//! They come back: recalled when the host's war is over, when the row's `until` holds, or when the next dated
//! declaration of ours is nearer than the return transfer; no send starts when that declaration is nearer than
//! the recall lock plus both transfers. Each day abroad writes one decision row with what was gained (army
//! experience now and at the send). A refused send is re-decided in the same pass with its cause: the game's
//! cap answer halves the group down to one division, then the next host; a recall refused waits a day.
//! Every decision row carries its inputs; an unread input is UNKNOWN, named, and stops the send.
use serde_json::{json, Value};

use super::{list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;

const DEFINES: [&str; 5] = [
    "VOLUNTEERS_PER_COUNTRY_ARMY",
    "VOLUNTEERS_DIVISIONS_REQUIRED",
    "VOLUNTEERS_TRANSFER_SPEED",
    "RECALL_VOLUNTEERS_AFTER_ARRIVAL_COOLDOWN",
    "SEND_VOLUNTEERS_AGAIN_COOLDOWN",
];
const ROLES_HELD: [&str; 4] = ["guard", "cover", "hold", "defend"];

/// A force row whose raise the game's army owner refused: its divisions go straight from their home armies.
pub(super) fn direct(state: &State, id: &str) -> bool {
    state.done.contains_key(&format!("voldirect:{id}"))
}

/// The raise's refusal names the army order's owner (the hosted core's units lane, or the ownership table):
/// the row is sent by division ids from now on.
pub(super) fn raise_refused_by_owner(
    state: &mut State,
    id: &str,
    why: &str,
    now: GameHour,
) -> bool {
    let owned =
        why.starts_with("tick_army_order_blocked") || why.starts_with("ownership_violation");
    if owned {
        state.done.entry(format!("voldirect:{id}")).or_insert(now);
    }
    owned
}

fn record(state: &State, rows: Vec<Value>) {
    crate::owners::append_records(state.issues.run_dir(), &rows);
}

/// The plan chose its wars: it has `volunteers` rows (open wars are then not ours to add).
fn limited(plan: &Value) -> bool {
    !list(plan, "volunteers").is_empty()
}

/// One host: the war it fights, where it comes from (a plan row or the open read), its rank.
#[derive(Clone, Debug)]
struct Host {
    tag: String,
    key: String,
    row: Option<Value>,
    states: i64,
}

fn holds(state: &mut State, tools: &dyn Tools, p: &Value, now: GameHour) -> bool {
    p.is_null() || super::judge(state, tools, p, now) == crate::plan_predicate::Truth::True
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v["values"][k].as_f64().or_else(|| v[k].as_f64())
}

/// The lane's pass (plan_volunteers::volunteers_step calls it once a day).
pub(super) fn wars_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !crate::fair_guard::Run::from_plan(plan).allows("volunteers") {
        return Ok(None);
    }
    let world = super::plan_volunteers::countries(tools);
    let rows_w = list(&world, "countries");
    let Some(me) = rows_w
        .iter()
        .find(|c| c["is_player"].as_bool() == Some(true))
        .cloned()
    else {
        record(
            state,
            vec![
                json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "hold",
            "why": "the countries read is UNKNOWN (no row of ours): no send, no recall decided",
            "inputs": {"countries": "UNKNOWN"}}),
            ],
        );
        return Ok(None);
    };
    let my_tag = text(&me["tag"]).to_string();
    let my_wars = strings(&me, "at_war_with");
    let at_war = |t: &str| -> Vec<String> {
        rows_w
            .iter()
            .find(|c| text(&c["tag"]) == t)
            .map(|c| strings(c, "at_war_with"))
            .unwrap_or_default()
    };
    // nothing abroad and no war to help: no further read
    let any_abroad = state
        .manage
        .volunteer_sent
        .iter()
        .any(|(k, v)| !v.is_empty() && (k.starts_with("war:") || direct(state, k)));
    let hosts = hosts(state, tools, plan, &world, &my_tag, now);
    if !any_abroad && hosts.is_empty() {
        return Ok(None);
    }
    let defs = tools
        .call("hoi4_defines", &json!({"names": DEFINES}))
        .unwrap_or(Value::Null);
    let per = num(&defs, DEFINES[0]);
    let floor = num(&defs, DEFINES[1]);
    let transfer = num(&defs, DEFINES[2]);
    let lock = num(&defs, DEFINES[3]);
    let next_war = super::plan_affairs::next_dated_day(state, plan, now);
    let days_to_war = next_war.map(|d| (d - now) as f64 / DAY as f64);
    let xp_now = tools.call("hoi4_doctrines", &json!({})).ok().and_then(|d| {
        d["experience"]["army"]["value"]
            .as_f64()
            .or_else(|| d["experience"]["army"].as_f64())
    });
    let unk = |v: Option<f64>| v.map_or(json!("UNKNOWN"), |x| json!(x));
    let inputs = json!({"at_war_with_us": my_wars, "per_own_division": unk(per), "divisions_required": unk(floor),
        "transfer_days": unk(transfer), "recall_lock_days": unk(lock), "days_to_next_dated_declaration": unk(days_to_war),
        "army_experience": unk(xp_now)});
    let mut out_rows = Vec::new();
    let mut lines = Vec::new();

    // 1. what is abroad: each day a row; recalled when its reason to stay is gone
    let abroad: Vec<(String, Vec<String>)> = state
        .manage
        .volunteer_sent
        .iter()
        .filter(|(k, v)| !v.is_empty() && (k.starts_with("war:") || direct(state, k)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let row_of = |key: &str| {
        list(plan, "volunteers")
            .iter()
            .find(|r| text(&r["id"]) == key)
            .cloned()
    };
    for (key, ids) in &abroad {
        let host = state
            .manage
            .volunteer_side
            .get(key)
            .cloned()
            .unwrap_or_default();
        let since = state
            .done
            .get(&format!("volsentat:{key}"))
            .copied()
            .unwrap_or(now);
        let xp0 = state
            .done
            .get(&format!("volxp:{key}"))
            .map(|x| *x as f64 / 100.0);
        if !my_wars.is_empty() {
            // the game brings them home when we go to war
            state.manage.volunteer_sent.remove(key);
            out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "home_by_war", "key": key,
                "host": host, "divisions": ids, "inputs": inputs}));
            continue;
        }
        let host_war = at_war(&host);
        let until = row_of(key)
            .map(|r| r["until"].clone())
            .unwrap_or(Value::Null);
        let until_holds = !until.is_null() && holds(state, tools, &until, now);
        let back_needs = transfer.map(|t| t + 1.0);
        let war_near = matches!((days_to_war, back_needs), (Some(d), Some(b)) if d <= b);
        let why = if host_war.is_empty() {
            Some("the host's war is over")
        } else if until_holds {
            Some("the row's until holds")
        } else if war_near {
            Some("our next dated declaration is nearer than the return transfer")
        } else {
            None
        };
        let Some(why) = why else {
            out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "abroad", "key": key,
                "host": host, "host_enemies": host_war, "divisions": ids, "days_abroad": (now - since) / DAY,
                "gained": {"army_experience_at_send": unk(xp0), "army_experience_now": unk(xp_now),
                    "combat_days": (now - since) / DAY},
                "inputs": inputs}));
            continue;
        };
        if state.skipped(now, "volrecall", key) {
            continue;
        }
        let args = json!({"action": "recall_volunteers", "country": host, "division_ids": ids,
            "request_id": super::plan_volunteers::rid(&["volw", "recall", key, &now.to_string()]),
            "lease_token": lease});
        let reply = match tools.call("hoi4_diplomacy_act", &args) {
            Err(e) if e.code == "action_unconfirmed" => Ok(json!({})),
            r => r,
        };
        match reply {
            Ok(_) => {
                state.manage.volunteer_sent.remove(key);
                state.done.insert(format!("volrecalled:{key}"), now);
                state.skip(now, "volunteers_done", key, 1_000_000 * DAY);
                lines.push(format!("volunteers: recall {key} from {host} ({why})"));
                out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "recall", "key": key,
                    "host": host, "divisions": ids, "why": why, "inputs": inputs}));
            }
            Err(e) => {
                // re-decided tomorrow with the cause (the game's recall lock, or the supply rule)
                state.skip(now, "volrecall", key, DAY);
                out_rows.push(
                    json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "recall_refused",
                    "key": key, "host": host, "why": why, "cause": e.code, "detail": e.message,
                    "next": "asked again tomorrow with the same inputs", "inputs": inputs}),
                );
            }
        }
    }

    // 2. sends
    let decline = |why: String, extra: Value| {
        json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "decline", "why": why, "extra": extra,
            "inputs": inputs})
    };
    let result = if hosts.is_empty() {
        None
    } else if !my_wars.is_empty() {
        out_rows.push(decline(
            "we are at war: the game keeps volunteers home".into(),
            Value::Null,
        ));
        None
    } else if per.is_none() || floor.is_none() {
        out_rows.push(decline(
            "the volunteer cap or floor is UNKNOWN (hoi4_defines unread)".into(),
            Value::Null,
        ));
        None
    } else if matches!((days_to_war, lock, transfer), (Some(d), Some(l), Some(t)) if d < l + 2.0 * t)
        || (days_to_war.is_some() && (lock.is_none() || transfer.is_none()))
    {
        out_rows.push(decline(
            "our next dated declaration is nearer than the recall lock plus both transfers (or one of them is UNKNOWN)".into(),
            Value::Null,
        ));
        None
    } else {
        send(
            state,
            tools,
            plan,
            lease,
            now,
            &hosts,
            per.unwrap_or(0.0),
            floor.unwrap_or(0.0),
            xp_now,
            &inputs,
            &mut out_rows,
        )?
    };
    record(state, out_rows);
    if let Some(l) = result {
        lines.push(l);
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// The hosts, ranked: the plan's rows (whose window holds) first, then the open wars.
fn hosts(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    world: &Value,
    my_tag: &str,
    now: GameHour,
) -> Vec<Host> {
    let rows_w = list(world, "countries");
    let me = rows_w.iter().find(|c| text(&c["tag"]) == my_tag);
    let my_faction = me
        .map(|c| text(&c["faction"]).to_string())
        .unwrap_or_default();
    let my_ideology = me
        .map(|c| text(&c["ideology"]).to_string())
        .unwrap_or_default();
    let eligible = |c: &Value| {
        let tag = text(&c["tag"]);
        let war = strings(c, "at_war_with");
        tag != my_tag
            && !war.is_empty()
            && !war.iter().any(|t| t == my_tag)
            && (my_faction.is_empty() || text(&c["faction"]) != my_faction)
    };
    let mut out: Vec<Host> = Vec::new();
    for row in list(plan, "volunteers") {
        let id = text(&row["id"]).to_string();
        let base = text(&row["target"]);
        if text(&row["kind"]) != "land"
            || id.is_empty()
            || base.is_empty()
            || !(row["form"].is_object() && direct(state, &id))
            || state.skipped(now, "volunteers_done", &id)
        {
            continue;
        }
        if !holds(state, tools, &row["when"], now)
            || (!row["until"].is_null() && holds(state, tools, &row["until"], now))
        {
            continue;
        }
        let tag = match state.manage.volunteer_side.get(&id) {
            Some(t) => t.clone(),
            None if row["side"].is_null() => base.to_string(),
            None => {
                let prefs = super::plan_volunteers::side_prefs(&row["side"]);
                match super::plan_volunteers::pick_side(base, &prefs, world) {
                    Some(t) => t,
                    None => continue,
                }
            }
        };
        if let Some(c) = rows_w
            .iter()
            .find(|c| text(&c["tag"]) == tag)
            .filter(|c| eligible(c))
        {
            out.push(Host {
                tag,
                key: id,
                row: Some(row.clone()),
                states: c["states"].as_i64().unwrap_or(0),
            });
        }
    }
    if !limited(plan) {
        let mut open: Vec<Host> = rows_w
            .iter()
            .filter(|c| {
                eligible(c) && !my_ideology.is_empty() && text(&c["ideology"]) == my_ideology
            })
            .filter(|c| !out.iter().any(|h| h.tag == text(&c["tag"])))
            .map(|c| Host {
                tag: text(&c["tag"]).to_string(),
                key: format!("war:{}", text(&c["tag"])),
                row: None,
                states: strings(c, "at_war_with")
                    .iter()
                    .filter_map(|e| rows_w.iter().find(|x| text(&x["tag"]) == e.as_str()))
                    .map(|x| x["states"].as_i64().unwrap_or(0))
                    .sum(),
            })
            .filter(|h| !state.skipped(now, "volunteers_done", &h.key))
            .collect();
        open.sort_by_key(|h| -h.states);
        out.extend(open);
    }
    out
}

/// The divisions that may go, best first: (army, id, why chosen).
fn candidates(
    state: &State,
    plan: &Value,
    supply: &Value,
    armies: &Value,
    templates: &[String],
) -> Vec<(String, String, String)> {
    let held: Vec<String> = list(plan, "army_layout")
        .iter()
        .filter(|r| ROLES_HELD.contains(&text(&r["role"])) || r["guard_states_in_order"].is_array())
        .map(|r| text(&r["name_hint"]).to_string())
        .filter(|n| !n.is_empty())
        .collect();
    let abroad: Vec<String> = state
        .manage
        .volunteer_sent
        .values()
        .flatten()
        .cloned()
        .collect();
    let size = |a: &str| {
        list(armies, "armies")
            .iter()
            .find(|x| text(&x["army"]) == a)
            .and_then(|x| x["division_count"].as_u64())
            .unwrap_or(0)
    };
    let stats = &supply["template_stats"];
    type Candidate = ((u8, i64, i64), String, String, String);
    let mut c: Vec<Candidate> = list(supply, "divisions")
        .iter()
        .filter_map(|d| {
            let army = text(&d["army"]);
            let id = text(&d["id"]);
            let t = text(&d["template"]);
            if army.is_empty() || id.is_empty() || abroad.iter().any(|x| x == id) {
                return None;
            }
            if state.op_owned.contains_key(army) || held.iter().any(|h| h == army) || size(army) < 2
            {
                return None;
            }
            let s = &stats[t];
            let speed = s["speed"].as_f64();
            let armor = s["armor"].as_f64().unwrap_or(0.0);
            let hard = s["hardness"].as_f64().unwrap_or(0.0);
            let (class, why) = if templates.iter().any(|x| x == t) {
                (0, "the plan row's template")
            } else if speed.is_some_and(|v| v > 0.0) {
                (1, "mobile (its template's read speed)")
            } else if speed.is_none() {
                (2, "template statistics UNKNOWN")
            } else {
                (3, "foot")
            };
            Some((
                (class, -(armor * 100.0) as i64, -(hard * 100.0) as i64),
                army.to_string(),
                id.to_string(),
                why.to_string(),
            ))
        })
        .collect();
    c.sort();
    c.into_iter().map(|(_, a, i, w)| (a, i, w)).collect()
}

#[allow(clippy::too_many_arguments)]
fn send(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    hosts: &[Host],
    per: f64,
    floor: f64,
    xp_now: Option<f64>,
    inputs: &Value,
    out_rows: &mut Vec<Value>,
) -> Result<Option<String>> {
    let supply = tools.call("hoi4_supply", &json!({})).unwrap_or(Value::Null);
    let armies = tools
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap_or(Value::Null);
    let own = list(&supply, "divisions").len() as f64;
    if own == 0.0 {
        out_rows.push(
            json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "decline",
            "why": "the division read is UNKNOWN (hoi4_supply empty): no send", "inputs": inputs}),
        );
        return Ok(None);
    }
    let abroad_n = state
        .manage
        .volunteer_sent
        .values()
        .map(Vec::len)
        .sum::<usize>() as f64;
    // own divisions read at home plus those abroad (the cap counts every division of ours)
    let cap = ((own + abroad_n) * per).floor() - abroad_n;
    let slack = own - floor - 1.0;
    let room = cap.min(slack).max(0.0) as usize;
    if room == 0 {
        out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "decline",
            "why": "the cap is full or the floor would not be met", "cap": cap, "floor_slack": slack,
            "own_divisions": own, "abroad": abroad_n, "inputs": inputs}));
        return Ok(None);
    }
    for host in hosts {
        if state.skipped(now, "volwar_try", &host.key) {
            continue;
        }
        let templates = host
            .row
            .as_ref()
            .map(|r| strings(&r["form"], "templates"))
            .unwrap_or_default();
        let cands = candidates(state, plan, &supply, &armies, &templates);
        let Some((army, _, _)) = cands.first().cloned() else {
            out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "decline", "host": host.tag,
                "why": "no division may go: every one is in an operation's or a holding army, or its army would be empty",
                "inputs": inputs}));
            return Ok(None);
        };
        // one army per call (the action's own form); the donor keeps one division
        let keep = list(&armies, "armies")
            .iter()
            .find(|x| text(&x["army"]) == army)
            .and_then(|x| x["division_count"].as_u64())
            .unwrap_or(1) as usize;
        let mut group: Vec<(String, String)> = cands
            .iter()
            .filter(|(a, _, _)| *a == army)
            .map(|(_, i, w)| (i.clone(), w.clone()))
            .take(room.min(keep.saturating_sub(1)).max(1))
            .collect();
        // the air permission is asked with the land send when an air row follows this one; a failed ask is
        // never repeated and the land send goes plain at once
        let rid_of = |k: &str| {
            text(&host.row.as_ref().map_or(Value::Null, |r| r["id"].clone())).to_string() + k
        };
        let mut air = host
            .row
            .as_ref()
            .is_some_and(|r| super::plan_volunteers::air_follows(plan, text(&r["id"])))
            && !state
                .done
                .contains_key(&format!("volairoff:{}", rid_of("")))
            && !state
                .done
                .contains_key(&format!("volairasked:{}", rid_of("")));
        while !group.is_empty() {
            let ids: Vec<String> = group.iter().map(|(i, _)| i.clone()).collect();
            let mut args = json!({"action": "send_volunteers", "country": host.tag, "army": army, "division_ids": ids,
                "request_id": super::plan_volunteers::rid(&["volw", "send", &host.key, &now.to_string(), &ids.len().to_string()]),
                "lease_token": lease});
            if air {
                args["air"] = json!(true);
            }
            match tools.call("hoi4_diplomacy_act", &args) {
                Ok(body) => {
                    if air {
                        state
                            .done
                            .insert(format!("volairasked:{}", rid_of("")), now);
                    }
                    let mut taken = strings(&body["receipt"]["detail"], "sent");
                    if taken.is_empty() {
                        taken = ids.clone();
                    }
                    state
                        .manage
                        .volunteer_sent
                        .entry(host.key.clone())
                        .or_default()
                        .extend(taken.clone());
                    state
                        .manage
                        .volunteer_side
                        .insert(host.key.clone(), host.tag.clone());
                    state
                        .done
                        .entry(format!("volsentat:{}", host.key))
                        .or_insert(now);
                    if let Some(x) = xp_now {
                        state
                            .done
                            .entry(format!("volxp:{}", host.key))
                            .or_insert((x * 100.0) as GameHour);
                    }
                    state.skip(now, "volunteers_sent", &host.key, 1_000_000 * DAY);
                    out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "send", "host": host.tag,
                        "key": host.key, "from_army": army, "divisions": taken,
                        "chosen": group.iter().map(|(i, w)| json!({"id": i, "why": w})).collect::<Vec<_>>(),
                        "cap": cap, "floor_slack": slack, "prior": host.row.is_some(), "inputs": inputs}));
                    let line = format!(
                        "volunteers: send {} division(s) from {army} to {} ({})",
                        taken.len(),
                        host.tag,
                        host.key
                    );
                    super::plan_manage::note(state, "volunteers", line.clone());
                    return Ok(Some(line));
                }
                Err(e) => {
                    // re-decided now with the cause: the cap answer halves the group, a wrong division leaves
                    // it, anything else moves on to the next host (this one is asked again next week)
                    out_rows.push(json!({"v": 1, "hour": now, "by": "lane:volunteers", "kind": "send_refused",
                        "host": host.tag, "key": host.key, "divisions": ids, "cause": e.code, "detail": e.message,
                        "inputs": inputs}));
                    if air {
                        state.done.insert(format!("volairoff:{}", rid_of("")), now);
                        air = false;
                        continue;
                    }
                    if e.code == "refused_by_game" && group.len() > 1 {
                        group.truncate(group.len() / 2);
                        continue;
                    }
                    if e.code == "not_found" && group.len() > 1 {
                        group.remove(0);
                        continue;
                    }
                    state.skip(
                        now,
                        "volwar_try",
                        &host.key,
                        super::plan_volunteers::retry_after(e.code),
                    );
                    break;
                }
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;

    type Answer = Box<dyn Fn(&Value, usize) -> Result<Value>>;

    /// A world at peace for us, the host's civil war on, two home armies (one the plan's layout holds).
    struct World {
        calls: std::cell::RefCell<Vec<Value>>,
        countries: std::cell::RefCell<Value>,
        answer: Answer,
    }
    fn world(answer: Answer) -> World {
        World {
            calls: Default::default(),
            countries: std::cell::RefCell::new(json!({"total_matching": 3, "countries": [
                {"tag": "AAA", "is_player": true, "ideology": "fascism", "states": 30, "at_war_with": []},
                {"tag": "HST", "ideology": "neutrality", "states": 16, "at_war_with": ["?7"]},
                {"tag": "?7", "ideology": "democratic", "states": 10, "at_war_with": ["HST"]}]})),
            answer,
        }
    }
    impl Tools for World {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            match name {
                "hoi4_diplomacy_countries" => Ok(self.countries.borrow().clone()),
                "hoi4_defines" => Ok(json!({"values": {"VOLUNTEERS_PER_COUNTRY_ARMY": 0.05,
                    "VOLUNTEERS_DIVISIONS_REQUIRED": 30, "VOLUNTEERS_TRANSFER_SPEED": 14,
                    "RECALL_VOLUNTEERS_AFTER_ARRIVAL_COOLDOWN": 180, "SEND_VOLUNTEERS_AGAIN_COOLDOWN": 180}})),
                "hoi4_doctrines" => Ok(json!({"experience": {"army": {"value": 42.0}}})),
                "hoi4_supply" => {
                    let mut d = Vec::new();
                    for k in 0..10 {
                        d.push(json!({"id": format!("g{k}"), "army": "Guard North", "template": "Fast"}));
                    }
                    for k in 0..27 {
                        d.push(
                            json!({"id": format!("i{k}"), "army": "Army 1", "template": "Foot"}),
                        );
                    }
                    for k in 0..3 {
                        d.push(
                            json!({"id": format!("m{k}"), "army": "Army 1", "template": "Fast"}),
                        );
                    }
                    d.retain(|x| {
                        !self.calls.borrow().iter().any(|c| {
                            c["ok"] == json!(true)
                                && strings(c, "division_ids")
                                    .iter()
                                    .any(|i| i == text(&x["id"]))
                        })
                    });
                    Ok(
                        json!({"divisions": d, "template_stats": {"Fast": {"speed": 8.0, "armor": 20.0, "hardness": 0.6},
                        "Foot": {"speed": 0.0, "armor": 0.0, "hardness": 0.0}}}),
                    )
                }
                "hoi4_armies" => Ok(
                    json!({"armies": [{"army": "Guard North", "division_count": 10},
                    {"army": "Army 1", "division_count": 30}]}),
                ),
                "hoi4_diplomacy_act" => {
                    let k = self.calls.borrow().len();
                    let r = (self.answer)(args, k);
                    let mut row = args.clone();
                    row["ok"] = json!(r.is_ok());
                    self.calls.borrow_mut().push(row);
                    r
                }
                _ => Ok(json!({})),
            }
        }
    }
    fn plan() -> Value {
        json!({"volunteers": [{"id": "vol_land", "kind": "land", "target": "HST", "side": ["fascism", "neutrality"],
                "when": "date >= 1936.7.1", "until": "date >= 1939.5.1",
                "form": {"templates": ["Fast"], "divisions": 1, "armies": [{"army": "Legion"}]}}],
            "army_layout": [{"id": "L_g", "name_hint": "Guard North", "role": "guard"}]})
    }
    fn sends(w: &World) -> Vec<Value> {
        w.calls
            .borrow()
            .iter()
            .filter(|c| c["action"] == json!("send_volunteers"))
            .cloned()
            .collect()
    }
    fn ok_all() -> Answer {
        Box::new(|a, _| Ok(json!({"receipt": {"detail": {"sent": a["division_ids"].clone()}}})))
    }

    #[test]
    fn a_foreign_war_with_the_rule_met_sends_up_to_the_computed_cap_and_never_the_cover() {
        let w = world(ok_all());
        let plan = plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        // the force's raise was refused by the army owner (chain36 fdf8a997 native.stderr:30717)
        assert!(raise_refused_by_owner(
            &mut state,
            "vol_land",
            "tick_army_order_blocked: hoi4_army_detach from the tick's volunteers lane",
            t0
        ));
        let out =
            super::super::plan_volunteers::volunteers_step(&mut state, &w, &plan, "l", t0).unwrap();
        assert!(
            out.as_deref()
                .is_some_and(|l| l.contains("send 2 division(s) from Army 1 to HST")),
            "{out:?}"
        );
        let s = sends(&w);
        assert_eq!(s.len(), 1);
        // 40 own divisions x 0.05 = 2; the plan's template first; never the guard army's
        let ids = strings(&s[0], "division_ids");
        assert_eq!(ids, vec!["m0", "m1"]);
        assert_eq!(s[0]["army"], json!("Army 1"));
        assert_eq!(s[0]["country"], json!("HST"));
        // the next day the cap is full: no send, and a row abroad
        let out = super::super::plan_volunteers::volunteers_step(
            &mut state,
            &w,
            &plan,
            "l",
            t0 + DAY + 1,
        )
        .unwrap();
        assert_eq!(sends(&w).len(), 1, "{out:?}");
        assert_eq!(
            state.manage.volunteer_sent.get("vol_land").map(Vec::len),
            Some(2)
        );
    }

    #[test]
    fn a_refused_send_is_re_decided_the_same_day_with_its_cause() {
        // the game's cap answer refuses the first group of two: one division goes in the same pass
        let w = world(Box::new(|a, k| {
            if k == 0 {
                Err(Error::new(
                    "refused_by_game",
                    "the game's own check refused the volunteers: the cap is full",
                ))
            } else {
                Ok(json!({"receipt": {"detail": {"sent": a["division_ids"].clone()}}}))
            }
        }));
        let plan = plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        raise_refused_by_owner(&mut state, "vol_land", "ownership_violation: x", t0);
        let out = wars_step(&mut state, &w, &plan, "l", t0).unwrap();
        let s = sends(&w);
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(strings(&s[0], "division_ids").len(), 2);
        assert_eq!(strings(&s[1], "division_ids").len(), 1);
        assert!(out.is_some());
    }

    #[test]
    fn they_come_back_ahead_of_a_dated_declaration_and_none_go_inside_the_lock() {
        let w = world(ok_all());
        let mut plan = plan();
        plan["diplomacy"] = json!([{"id": "dw", "action": "declare_war", "target": "ZZZ", "when": "date >= 1938.1.1"}]);
        let mut state = State::default();
        raise_refused_by_owner(&mut state, "vol_land", "tick_army_order_blocked", 0);
        // less than the 180-day lock plus two transfers before the declaration: nothing goes
        let late = crate::plan_predicate::date_hour("1937.8.1").unwrap();
        assert!(wars_step(&mut state, &w, &plan, "l", late)
            .unwrap()
            .is_none());
        assert!(sends(&w).is_empty());
        // sent early, abroad a while, recalled once the declaration is nearer than the return transfer
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        wars_step(&mut state, &w, &plan, "l", t0).unwrap();
        assert_eq!(sends(&w).len(), 1);
        let mid = crate::plan_predicate::date_hour("1937.6.1").unwrap();
        assert!(wars_step(&mut state, &w, &plan, "l", mid)
            .unwrap()
            .is_none());
        let near = crate::plan_predicate::date_hour("1937.12.20").unwrap();
        let out = wars_step(&mut state, &w, &plan, "l", near).unwrap();
        assert!(
            out.as_deref()
                .is_some_and(|l| l.contains("recall vol_land from HST")),
            "{out:?}"
        );
        let rec: Vec<Value> = w
            .calls
            .borrow()
            .iter()
            .filter(|c| c["action"] == json!("recall_volunteers"))
            .cloned()
            .collect();
        assert_eq!(rec.len(), 1);
        assert_eq!(strings(&rec[0], "division_ids"), vec!["m0", "m1"]);
    }

    #[test]
    fn the_war_ending_brings_them_back_and_a_refused_recall_is_asked_again_tomorrow() {
        let w = world(Box::new(|a, k| {
            if a["action"] == json!("recall_volunteers") && k == 1 {
                Err(Error::new("refused_by_game", "recall lock"))
            } else {
                Ok(json!({"receipt": {"detail": {"sent": a["division_ids"].clone()}}}))
            }
        }));
        let plan = plan();
        let mut state = State::default();
        raise_refused_by_owner(&mut state, "vol_land", "tick_army_order_blocked", 0);
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        wars_step(&mut state, &w, &plan, "l", t0).unwrap();
        *w.countries.borrow_mut() = json!({"countries": [
            {"tag": "AAA", "is_player": true, "ideology": "fascism", "states": 30, "at_war_with": []},
            {"tag": "HST", "ideology": "neutrality", "states": 26, "at_war_with": []}]});
        let t1 = t0 + 100 * DAY;
        assert!(wars_step(&mut state, &w, &plan, "l", t1).unwrap().is_none());
        assert_eq!(
            state.manage.volunteer_sent.get("vol_land").map(Vec::len),
            Some(2)
        );
        let out = wars_step(&mut state, &w, &plan, "l", t1 + DAY).unwrap();
        assert!(
            out.as_deref()
                .is_some_and(|l| l.contains("the host's war is over")),
            "{out:?}"
        );
        assert!(!state.manage.volunteer_sent.contains_key("vol_land"));
    }

    #[test]
    fn an_open_war_of_our_ideology_is_a_candidate_when_the_plan_chose_no_wars() {
        let w = world(ok_all());
        *w.countries.borrow_mut() = json!({"countries": [
            {"tag": "AAA", "is_player": true, "ideology": "fascism", "states": 30, "at_war_with": []},
            {"tag": "OPN", "ideology": "fascism", "states": 20, "at_war_with": ["VIC"]},
            {"tag": "VIC", "ideology": "neutrality", "states": 12, "at_war_with": ["OPN"]}]});
        let mut plan = json!({"army_layout": []});
        plan["volunteers"] = json!([{"id": "att", "kind": "attache", "target": "VIC"}]);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        assert!(wars_step(&mut state, &w, &plan, "l", t0).unwrap().is_none());
        plan["volunteers"] = json!([]);
        let out = wars_step(&mut state, &w, &plan, "l", t0 + DAY).unwrap();
        assert!(
            out.as_deref()
                .is_some_and(|l| l.contains("to OPN (war:OPN)")),
            "{out:?}"
        );
        // mobile first by the template's read speed (no plan template for an open war)
        assert_eq!(strings(&sends(&w)[0], "division_ids"), vec!["m0", "m1"]);
    }
}
