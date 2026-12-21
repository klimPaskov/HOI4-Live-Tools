//! A PLANNED WAR IS ALWAYS FOUGHT: the declaration lane's route check (a child of plan_affairs).
//!
//! A dated declaration's `when` is the plan's intent, not a script: the game itself needs only a
//! war goal on the target (or the war already running) for a legal declaration. Once a game day,
//! for every dated declaration not yet sent, the lane reads how long each unmet precondition still
//! needs and whether it can hold by the planned day, and changes the route THEN, not at the
//! deadline:
//! - a `focus_completed:` atom (the focus is the plan's way to the war goal): its remaining chain
//!   from the game's focus reader (`hoi4_focus_available` chain_days) against the days left. Late
//!   (or unreadable: UNKNOWN counts against waiting on it) -> the route turns to justifying the war
//!   goal directly, started at its lead before the planned day (the plan's `justify_days` when it
//!   names one, else the goal's life from common/wargoals so the goal cannot lapse before the war
//!   day, else at once with the justification time named UNKNOWN); the focus atom is dropped for
//!   this declaration only.
//! - a `controls_state:` atom (never a game requirement for a declaration): read who holds the
//!   state; held by a country we are not at war with (or by the target itself: only this war
//!   gives it) and no other plan row names the holder or the state -> obsolete, dropped.
//!
//! Every change is one `route_changed` decision row with its inputs and reason. The plan file is
//! never edited: the row keeps its date; the date atom and every other atom stay. Nothing here
//! declares: the declaration still goes through the lane's own gates on or after its date.

use super::*;

/// The marker of a focus route replaced by justification (`route:focus:<dip key>`).
fn focus_key(key: &str) -> String {
    format!("route:focus:{key}")
}
/// The marker of one atom dropped as obsolete (`route:drop:<dip key>:<atom>`).
fn drop_key(key: &str, atom: &str) -> String {
    format!("route:drop:{key}:{atom}")
}

/// The dip key of a declaration row (None for any other row).
fn declaration_key(row: &Value) -> Option<(String, String)> {
    let action = dip_action(text(&row["action"]))?;
    if action != "declare_war" {
        return None;
    }
    let target = dip_target(row);
    Some((dip_key(row, &action, &target), target))
}

/// The `when` a plan row is judged by: a declaration's own minus the atoms its route dropped (a
/// focus replaced by justification, an obsolete controlled state); any other row's own. Only
/// atoms directly under `all` (or the bare atom) are dropped; `any` and `not` keep theirs.
pub fn row_when(state: &State, row: &Value) -> Value {
    let Some((key, _)) = declaration_key(row) else {
        return row["when"].clone();
    };
    let focus = state.done.contains_key(&focus_key(&key));
    let prefix = format!("route:drop:{key}:");
    let dropped: HashSet<&str> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(prefix.as_str()))
        .collect();
    if !focus && dropped.is_empty() {
        return row["when"].clone();
    }
    let gone = |s: &str| {
        let s = s.trim();
        dropped.contains(s)
            || (focus && (s.starts_with("focus_completed:") || s.starts_with("focus_done:")))
    };
    fn strip(v: &Value, gone: &dyn Fn(&str) -> bool) -> Value {
        match v {
            Value::String(s) if gone(s) => Value::Null,
            Value::Object(m) if m.contains_key("all") => {
                let kept: Vec<Value> = m["all"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|x| strip(x, gone))
                    .filter(|x| !x.is_null())
                    .collect();
                if kept.is_empty() {
                    Value::Null
                } else {
                    json!({"all": kept})
                }
            }
            other => other.clone(),
        }
    }
    strip(&row["when"], &gone)
}

/// Unmet atoms of `when` by name (`focus_completed:K`, `controls_state:N`), as unmet_atoms names them.
fn unmet(state: &State, tools: &dyn Tools, when: &Value, now: GameHour) -> Vec<String> {
    if when.is_null() {
        return Vec::new();
    }
    let mut ctx = crate::plan_predicate::Ctx::new(tools, now);
    ctx.phase = state.strategy.phase_id();
    crate::plan_predicate::unmet_atoms(when, &mut ctx)
        .iter()
        .filter(|u| u["now"] == json!(false) || u["holds"] == json!(false))
        .map(|u| text(&u["atom"]).trim().to_string())
        .collect()
}

/// The holder (controller) of state `id` from a hoi4_states read: the listed row with that id,
/// else the read's own top level when it is that one state. Pure.
fn holder_of(read: &Value, id: i64) -> Option<String> {
    let rows = list(read, "states");
    let row = rows
        .iter()
        .find(|r| r["state_id"].as_i64() == Some(id) || r["id"].as_i64() == Some(id))
        .or_else(|| (rows.is_empty() && read["controller"].is_string()).then_some(read));
    row.and_then(|r| r["controller"].as_str().or(r["owner"].as_str()))
        .map(str::to_string)
}

/// Plan rows other than `this` that name `tag` as an enemy or target, or state `id` as their
/// target: a planned step that could give the state before the war day. Pure.
fn rows_giving(plan: &Value, this: &Value, tag: &str, id: i64) -> Vec<String> {
    let mut out = Vec::new();
    for section in ["diplomacy", "operations", "invasions"] {
        for r in list(plan, section) {
            if std::ptr::eq(r, this) {
                continue;
            }
            let names_tag =
                text(&r["target"]) == tag || strings(r, "enemies").iter().any(|e| e == tag);
            let names_state = r["target_state"].as_i64() == Some(id);
            if names_tag || names_state {
                out.push(format!("{section}:{}", text(&r["id"])));
            }
        }
    }
    out
}

/// The plan's own justification estimate in days (the row's or a justify row's `justify_days`
/// above zero); None when it names none.
fn plan_justify_days(plan: &Value, row: &Value, target: &str) -> Option<i64> {
    justify_items(plan, target)
        .iter()
        .filter_map(|j| j["justify_days"].as_i64())
        .chain(row["justify_days"].as_i64())
        .find(|d| *d > 0)
}

/// The war goal type the direct route justifies: the game's own goal on chosen states.
const ROUTE_GOAL: &str = "take_state";

/// The state the justification names, with its name as the state read gives it: one the plan's
/// rows aim at (`vp_targets[].state`, operations' `target_state`) that the target owns now, else the
/// target's state with the most victory points; one state, the cheapest goal. Pure over the
/// target's states read.
fn goal_states(plan: &Value, target_states: &Value, target: &str) -> Vec<(i64, Option<String>)> {
    let owned: Vec<&Value> = list(target_states, "states")
        .iter()
        .filter(|s| s["owner"].as_str() == Some(target))
        .collect();
    let id = |s: &Value| s["state_id"].as_i64().or(s["id"].as_i64());
    let named = |s: &Value| id(s).map(|i| (i, s["name"].as_str().map(str::to_string)));
    let aimed: Vec<i64> = list(plan, "vp_targets")
        .iter()
        .filter_map(|v| v["state"].as_i64())
        .chain(
            list(plan, "operations")
                .iter()
                .filter_map(|o| o["target_state"].as_i64()),
        )
        .collect();
    if let Some(s) = aimed
        .iter()
        .find_map(|a| owned.iter().find(|s| id(s) == Some(*a)))
    {
        return named(s).into_iter().collect();
    }
    // victory points as the states read lists them (`victory_points[].victory_points`, or a total)
    let vp = |s: &Value| -> f64 {
        s["victory_points_total"].as_f64().unwrap_or_else(|| {
            list(s, "victory_points")
                .iter()
                .filter_map(|v| v["victory_points"].as_f64().or(v["value"].as_f64()))
                .sum()
        })
    };
    owned
        .iter()
        .max_by(|a, b| vp(a).total_cmp(&vp(b)))
        .and_then(|s| named(s))
        .into_iter()
        .collect()
}

/// The done-memory prefix of the state a justification was last chosen on (`route:pick:<target>:<id>:<name>`).
fn pick_prefix(target: &str) -> String {
    format!("route:pick:{target}:")
}

/// The state to justify on and where it came from: the target's states read now; else the pick an
/// earlier read made; else the target's capital (history/countries via hoi4_diplomacy_state
/// `capitals`), named by its own state read. None when none of them answers.
fn pick_state(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    ds: Option<&Value>,
    target: &str,
    now: GameHour,
) -> Option<(i64, Option<String>, &'static str)> {
    let read = tools.call("hoi4_states", &json!({"query": target})).ok();
    if let Some((id, name)) = read
        .as_ref()
        .and_then(|r| goal_states(plan, r, target).into_iter().next())
    {
        let prefix = pick_prefix(target);
        state.done.retain(|k, _| !k.starts_with(&prefix));
        state.done.insert(
            format!("{prefix}{id}:{}", name.clone().unwrap_or_default()),
            now,
        );
        return Some((id, name, "the target's states read"));
    }
    let prefix = pick_prefix(target);
    let kept = state.done.keys().find_map(|k| {
        let (id, name) = k.strip_prefix(&prefix)?.split_once(':')?;
        Some((
            id.parse::<i64>().ok()?,
            (!name.is_empty()).then(|| name.to_string()),
        ))
    });
    if let Some((id, name)) = kept {
        return Some((id, name, "an earlier states read"));
    }
    let capital = ds.and_then(|d| d["capitals"][target].as_i64())?;
    let name = tools
        .call("hoi4_states", &json!({"query": capital.to_string()}))
        .ok()
        .and_then(|r| {
            r["name"].as_str().map(str::to_string).or_else(|| {
                list(&r, "states")
                    .iter()
                    .find(|s| s["state_id"].as_i64() == Some(capital))
                    .and_then(|s| s["name"].as_str().map(str::to_string))
            })
        });
    Some((capital, name, "the target's capital (history/countries)"))
}

/// Refusal codes of the order's FORM (the tool cannot take this shape now), not of the game: the
/// lane sends the other form the same pass instead of repeating this one.
const FORM_CODES: [&str; 4] = [
    "in_process_unavailable",
    "invalid_arguments",
    "dialog_unsupported",
    "skipped",
];

/// Once a game day per dated declaration not yet sent: the route check (module doc). Returns the
/// decision rows (`route_changed`, `route_blocked`).
pub fn declaration_route(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    plan: &Value,
    row: &Value,
    now: GameHour,
) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    let Some((key, target)) = declaration_key(row) else {
        return Ok(rows);
    };
    let Some(day) = planned_day(row) else {
        return Ok(rows);
    };
    if target.len() != 3 || state.done.contains_key(&key) {
        return Ok(rows);
    }
    let daily = format!("route:day:{key}");
    if state
        .done
        .get(&daily)
        .is_some_and(|at| at / DAY == now / DAY)
    {
        return Ok(rows);
    }
    state.done.insert(daily, now);
    if super::super::judge(state, tools, &json!(format!("at_war_with:{target}")), now)
        == Truth::True
    {
        return Ok(rows);
    }
    let id = text(&row["id"]).to_string();
    let left_days = (day - now) as f64 / DAY as f64;
    let base = json!({"v": 1, "hour": now, "by": "lane:diplomacy", "row": id, "target": target,
        "planned": super::super::hour_ymd(day), "days_left": (left_days * 10.0).round() / 10.0});
    let when = row_when(state, row);
    let unmet = unmet(state, tools, &when, now);

    // (1) controlled states: obsolete when nothing planned can give them by the war day
    let me = tools
        .call("hoi4_overview", &json!({}))
        .ok()
        .and_then(|o| o["player"].as_str().map(str::to_string));
    for atom in unmet.iter().filter(|a| a.starts_with("controls_state:")) {
        let Some(sid) = atom["controls_state:".len()..].trim().parse::<i64>().ok() else {
            continue;
        };
        let holder = tools
            .call("hoi4_states", &json!({"query": sid.to_string()}))
            .ok()
            .and_then(|r| holder_of(&r, sid));
        let mut unknown = Vec::new();
        if holder.is_none() {
            unknown.push("holder (hoi4_states unread)");
        }
        if me.is_none() {
            unknown.push("own tag (hoi4_overview unread)");
        }
        let at_war = holder
            .as_ref()
            .map(|h| super::super::judge(state, tools, &json!(format!("at_war_with:{h}")), now));
        if at_war == Some(Truth::Unknown) {
            unknown.push("at war with the holder");
        }
        let giving = holder
            .as_deref()
            .filter(|h| *h != target)
            .map(|h| rows_giving(plan, row, h, sid))
            .unwrap_or_default();
        let obsolete = unknown.is_empty()
            && holder.as_deref() != me.as_deref()
            && at_war == Some(Truth::False)
            && giving.is_empty();
        if !obsolete {
            continue;
        }
        state.done.insert(drop_key(&key, atom), now);
        let mut r = base.clone();
        r["kind"] = json!("route_changed");
        r["route"] = json!("drop_obsolete");
        r["atom"] = json!(atom);
        r["inputs"] = json!({"holder": holder, "own": me, "at_war_with_holder": false,
            "plan_rows_giving": giving, "game_requires": false});
        r["why"] = json!(format!(
            "{atom} cannot hold by {}: state {sid} is held by {}, not at war with us{}, and no plan row gives it; a controlled state is no game requirement for a declaration: dropped for {id}, the row keeps its date",
            super::super::hour_ymd(day),
            holder.as_deref().unwrap_or("?"),
            if holder.as_deref() == Some(target.as_str()) { " (the target: only this war gives it)" } else { "" }
        ));
        rows.push(r);
    }

    // (2) focus atoms: the focus is the plan's way to the war goal; late -> justify directly
    let focus_atoms: Vec<String> = unmet
        .iter()
        .filter(|a| a.starts_with("focus_completed:") || a.starts_with("focus_done:"))
        .cloned()
        .collect();
    let lead_justify = plan_justify_days(plan, row, &target);
    let routed = state.done.contains_key(&focus_key(&key));
    let ds = (!focus_atoms.is_empty() || routed)
        .then(|| tools.call("hoi4_diplomacy_state", &json!({})).ok())
        .flatten();
    let life = ds
        .as_ref()
        .and_then(|d| d["wargoal_expire_days"][ROUTE_GOAL].as_i64());
    // the justification's start: the plan's own lead; else the goal's life (it cannot lapse
    // before the war day); else now (the justification time UNKNOWN counts against waiting)
    // the game's own justification time (the justify dialog's text, read by a preview) first
    let game_days = jdays(state, &key);
    let (start, source) = match (game_days, lead_justify, life) {
        (Some(g), _, _) => (day - g * DAY, "the game's justify dialog"),
        (None, Some(j), _) => (day - j * DAY, "plan justify_days"),
        (None, None, Some(l)) => (day - l * DAY, "common/wargoals expire"),
        (None, None, None) => (now, "UNKNOWN: justified at once"),
    };
    if !focus_atoms.is_empty() && !state.done.contains_key(&focus_key(&key)) {
        let keys: Vec<&str> = focus_atoms
            .iter()
            .filter_map(|a| a.split_once(':').map(|(_, k)| k.trim()))
            .collect();
        let reply = tools
            .call("hoi4_focus_available", &json!({"focuses": keys}))
            .ok();
        let need: Vec<(String, Option<f64>)> = keys
            .iter()
            .map(|k| {
                let days = reply.as_ref().and_then(|r| {
                    list(r, "focuses")
                        .iter()
                        .find(|f| f["focus"].as_str() == Some(*k))
                        .and_then(|f| f["chain_days"].as_f64())
                });
                (k.to_string(), days)
            })
            .collect();
        let unknown: Vec<&str> = need
            .iter()
            .filter(|(_, d)| d.is_none())
            .map(|(k, _)| k.as_str())
            .collect();
        let longest = need.iter().filter_map(|(_, d)| *d).fold(0.0_f64, f64::max);
        // the goal must stand by the war day: the justification's own lead comes off the time left
        let room = left_days - game_days.or(lead_justify).unwrap_or(0) as f64;
        // a focus time the reader does not give is UNKNOWN: it counts against waiting on the
        // focus once the justification would have to start (never earlier: a far focus is
        // often not on the reader yet)
        let late = longest > room || (!unknown.is_empty() && now >= start);
        if late {
            state.done.insert(focus_key(&key), now);
            let mut r = base.clone();
            r["kind"] = json!("route_changed");
            r["route"] = json!("justify_war_goal");
            r["atoms"] = json!(focus_atoms);
            r["inputs"] = json!({"focus_chain_days": need.iter().map(|(k, d)| json!({"focus": k, "chain_days": d})).collect::<Vec<_>>(),
                "days_left": base["days_left"], "justify_days": lead_justify,
                "justify_days_source": if lead_justify.is_some() { "plan" } else { "UNKNOWN (the game's time is not read; the goal's life bounds the start)" },
                "unknown": unknown});
            r["why"] = json!(if unknown.is_empty() {
                format!(
                    "the focus chain needs {longest:.0} days and {:.0} are left to {} (less the justification's {} days): the war goal is justified directly; the focus no longer holds {id}",
                    left_days, super::super::hour_ymd(day), lead_justify.unwrap_or(0)
                )
            } else {
                format!(
                    "the focus time of {} is UNKNOWN (not on the game's focus reader): it counts against waiting on it; the war goal is justified directly for {}",
                    unknown.join(", "), super::super::hour_ymd(day)
                )
            });
            rows.push(r);
        }
    }

    // (3) the direct route: once a day while the route is on and no goal stands, the lane acts or
    // writes why it cannot; a justification counts only while the game shows it running
    if !state.done.contains_key(&focus_key(&key)) {
        return Ok(rows);
    }
    let goal = super::super::judge(
        state,
        tools,
        &json!(format!("wargoal_against:{target}")),
        now,
    );
    if goal == Truth::True {
        // (4) a goal that stands only after the war day: the war goes the first day it stands
        if state.done.contains_key(&format!("route:justifying:{key}"))
            && now > day
            && !state.done.contains_key(&format!("route:late:{key}"))
        {
            state.done.insert(format!("route:late:{key}"), now);
            let mut r = base.clone();
            r["kind"] = json!("route_changed");
            r["route"] = json!("declare_late");
            r["days_late"] = json!((now - day) / DAY);
            r["why"] = json!(format!(
                "the war goal on {target} stands {} days after the war day {}: the war is declared today, the first day the goal exists, never skipped",
                (now - day) / DAY,
                super::super::hour_ymd(day)
            ));
            rows.push(r);
        }
        return Ok(rows);
    }
    let mut r = base.clone();
    r["route"] = json!("justify_war_goal");
    // a justification sent earlier: verified each day by the game's view (its Cancel Justification
    // row), never by the order's receipt alone; own_war_goals lists a goal only once it stands
    if let Some(sent) = state.done.get(&format!("route:justifying:{key}")).copied() {
        match justifying_in_view(tools, lease, &target) {
            Some(true) => {
                let end = game_days.map(|g| sent + g * DAY);
                r["kind"] = json!("justification_running");
                r["inputs"] = json!({"sent": super::super::hour_ymd(sent), "justify_days_game": game_days,
                    "view": "Cancel Justification offered"});
                r["end"] = json!(end.map(super::super::hour_ymd));
                r["days_late"] = json!(end.map(|e| ((e - day) / DAY).max(0)));
                r["why"] = json!(match end {
                    Some(e) if e > day => format!(
                        "the justification on {target} runs (sent {}), ends {}: {} days after the war day {}; the war is declared the first day the goal stands",
                        super::super::hour_ymd(sent), super::super::hour_ymd(e), (e - day) / DAY, super::super::hour_ymd(day)),
                    Some(e) => format!("the justification on {target} runs (sent {}), ends {}, before the war day {}",
                        super::super::hour_ymd(sent), super::super::hour_ymd(e), super::super::hour_ymd(day)),
                    None => format!("the justification on {target} runs (sent {}), its end UNKNOWN (the dialog's time was not read)",
                        super::super::hour_ymd(sent)),
                });
                rows.push(r);
                return Ok(rows);
            }
            None => {
                r["kind"] = json!("route_blocked");
                r["inputs"] = json!({"sent": super::super::hour_ymd(sent), "view": "UNKNOWN (hoi4_diplomacy unread)"});
                r["why"] = json!(format!("whether the justification on {target} runs is UNKNOWN (the diplomacy view unread); checked again tomorrow, nothing resent blind"));
                rows.push(r);
                return Ok(rows);
            }
            Some(false) => {
                // accepted, but nothing runs and no goal stands: a failed order, re-decided now
                state.done.remove(&format!("route:justifying:{key}"));
                let mut f = base.clone();
                f["kind"] = json!("route_blocked");
                f["route"] = json!("justify_war_goal");
                f["why"] = json!(format!(
                    "the justification on {target} sent {} is not running (no Cancel Justification in the view) and no goal stands: the order had no effect; decided again today",
                    super::super::hour_ymd(sent)));
                rows.push(f);
            }
        }
    }
    let Some((sid, sname, picked)) = pick_state(state, tools, plan, ds.as_ref(), &target, now)
    else {
        r["kind"] = json!("route_blocked");
        r["inputs"] =
            json!({"war_goal_key": ROUTE_GOAL, "state_read": "UNKNOWN", "capital": "UNKNOWN"});
        r["why"] = json!(format!(
            "no state of {target} read and no capital known to justify a goal on; again tomorrow"
        ));
        rows.push(r);
        return Ok(rows);
    };
    let names = ds
        .as_ref()
        .map(|d| d["wargoal_names"].clone())
        .unwrap_or(Value::Null);
    let mut goal_name = names[ROUTE_GOAL].as_str().map(str::to_string);
    let (mut sid, mut sname) = (sid, sname);
    // THE BEST REASON: every war goal type the game offers against the target now,
    // each previewed on its best state for the game's own days and political power (nothing
    // sent); the goal that stands soonest is justified, then the cheaper, then the one on the state
    // the plan aims at. A core or claim goal is shorter than Conquer. Once a month before the start
    // and every day it is due; one row names every candidate and the pick.
    let mut look = Value::Null;
    let fresh = state
        .done
        .get(&format!("route:look:{key}"))
        .is_some_and(|t| now - t < 30 * DAY);
    if now >= start || !fresh {
        state.done.insert(format!("route:look:{key}"), now);
        let aimed = aimed_names(plan, tools, &target);
        if let Some(choice) = choose_goal(tools, lease, &target, &aimed, sname.as_deref()) {
            let mut c = base.clone();
            c["kind"] = json!("goal_choice");
            c["candidates"] = json!(choice.rows);
            c["pick"] = json!(choice.pick.as_ref().map(|p| json!({"war_goal": p.goal, "state": p.state, "days": p.look.days, "political_power": p.look.pp})));
            if let Some(p) = &choice.pick {
                let prefix = format!("route:jdays:{key}:");
                state.done.retain(|k, _| !k.starts_with(&prefix));
                if let Some(d) = p.look.days {
                    state.done.insert(format!("{prefix}{d}"), now);
                }
                let gprefix = format!("route:goal:{key}:");
                state.done.retain(|k, _| !k.starts_with(&gprefix));
                state.done.insert(
                    format!(
                        "{gprefix}{}|{}",
                        p.goal,
                        p.state.clone().unwrap_or_default()
                    ),
                    now,
                );
                look = json!({"days": p.look.days, "political_power": p.look.pp, "send_enabled": p.look.send, "text": p.look.text});
                c["why"] = json!(format!("{} candidates against {target}; the pick stands soonest: {} on {} in {} days for {} political power",
                    choice.rows.len(), p.goal, p.state.as_deref().unwrap_or("the country"),
                    p.look.days.map_or("UNKNOWN".to_string(), |d| d.to_string()),
                    p.look.pp.map_or("UNKNOWN".to_string(), |x| format!("{x:.0}"))));
                rows.push(c);
                if p.look.send == Some(false) {
                    let pp_short = p.look.text.to_lowercase().contains("political power");
                    r["kind"] = json!("route_blocked");
                    r["cause"] = json!(if pp_short {
                        "political_power"
                    } else {
                        "game_refuses"
                    });
                    r["inputs"] =
                        json!({"preview": look, "state_name": p.state, "war_goal": p.goal});
                    r["why"] = json!(format!(
                        "the game does not let the justification on {target} ({} {}) go: {}; the lane asks again tomorrow{}",
                        p.goal, p.state.as_deref().unwrap_or(""), p.look.text,
                        if pp_short { " and the planner is told to keep the political power for it" } else { "" }));
                    if pp_short {
                        wake(state, plan, now, 29, &format!("justify_pp:{key}"),
                            format!("the war goal on {target} needs political power the lane does not have ({}); keep it for the planned war {}",
                                p.look.text, super::super::hour_ymd(day)),
                            json!({"target": target, "preview": look}));
                    }
                    rows.push(r);
                    return Ok(rows);
                }
            } else {
                c["why"] = json!(format!(
                    "no war goal type against {target} previewed with a time (candidates: {})",
                    choice.rows.len()
                ));
                rows.push(c);
            }
        }
    }
    // the last pick stands until the next look
    let gprefix = format!("route:goal:{key}:");
    if let Some((g, st)) = state.done.keys().find_map(|k| {
        k.strip_prefix(gprefix.as_str())?
            .split_once('|')
            .map(|(a, b)| (a.to_string(), b.to_string()))
    }) {
        if st != sname.clone().unwrap_or_default() && !st.is_empty() {
            sid = state_id_by_name(tools, &target, &st).unwrap_or(sid);
            sname = Some(st);
        }
        goal_name = Some(g);
    }
    let goal_key = goal_name
        .as_deref()
        .and_then(|g| {
            names.as_object().and_then(|m| {
                m.iter()
                    .find(|(_, v)| v.as_str() == Some(g))
                    .map(|(k, _)| k.clone())
            })
        })
        .unwrap_or_else(|| ROUTE_GOAL.to_string());
    let start = match jdays(state, &key) {
        Some(g) => day - g * DAY,
        None => start,
    };
    if now < start {
        return Ok(rows);
    }
    // THE FORM THE TOOL TAKES TODAY FIRST: the view's dialog by the goal's display name and the
    // state's name (both from the game: localisation, the states read); the module's form by key
    // and id when the view's is refused as a form or had no effect
    let mut forms: Vec<(&str, Value)> = Vec::new();
    if let (Some(g), Some(n)) = (&goal_name, &sname) {
        forms.push((
            "view",
            json!({"action": "justify_war_goal", "country": target, "war_goal": g, "states": [n]}),
        ));
    }
    forms.push(("module", json!({"action": "justify_war_goal", "country": target, "war_goal_key": goal_key, "state_ids": [sid]})));
    let mut tried = Vec::new();
    let mut accepted: Option<&str> = None;
    for (form, args) in forms {
        let (ok, why) = state.act(tools, lease, "hoi4_diplomacy_act", args, "dp")?;
        let done = ok || code(&why) == "nothing_to_change";
        // the effect, not the receipt: the view shows the justification running
        let running = if done {
            justifying_in_view(tools, lease, &target)
        } else {
            None
        };
        tried.push(json!({"form": form, "ok": ok, "why": why, "running": running}));
        if done && running != Some(false) {
            accepted = Some(form);
            break;
        }
        if !done && !FORM_CODES.contains(&code(&why)) {
            break;
        }
    }
    let game_days = jdays(state, &key);
    r["inputs"] = json!({"war_goal_key": goal_key, "war_goal": goal_name, "state_id": sid, "state_name": sname,
        "state_from": picked, "start": super::super::hour_ymd(start), "start_source": source,
        "justify_days_game": game_days, "justify_days": lead_justify, "goal_life_days": life,
        "goal_now": format!("{goal:?}"), "preview": look, "forms": tried});
    let Some(form) = accepted else {
        r["kind"] = json!("route_blocked");
        r["why"] = json!(format!(
            "justify_war_goal {ROUTE_GOAL} on {target} state {sid} for the war day {}: no form took effect (inputs.forms: the receipt and whether the view shows it running); again tomorrow",
            super::super::hour_ymd(day)
        ));
        rows.push(r);
        return Ok(rows);
    };
    state.done.insert(format!("route:justifying:{key}"), now);
    for j in justify_items(plan, &target) {
        state
            .done
            .entry(dip_key(j, "justify_war_goal", &target))
            .or_insert(now);
    }
    let end = game_days.map(|g| now + g * DAY);
    r["kind"] = json!("route_changed");
    r["running"] = tried.last().map_or(Value::Null, |t| t["running"].clone());
    r["end"] = json!(end.map(super::super::hour_ymd));
    r["days_late"] = json!(end.map(|e| ((e - day) / DAY).max(0)));
    r["why"] = json!(format!(
        "justify_war_goal {ROUTE_GOAL} on {target} {} (state {sid}) sent by the {form} form (running in the view: {}); {}",
        sname.as_deref().unwrap_or("?"),
        r["running"],
        match end {
            Some(e) if e > day => format!("it ends {}, {} days after the war day {}: the war is declared the first day the goal stands, never skipped",
                super::super::hour_ymd(e), (e - day) / DAY, super::super::hour_ymd(day)),
            Some(e) => format!("it ends {}, before the war day {}", super::super::hour_ymd(e), super::super::hour_ymd(day)),
            None => "its end UNKNOWN (the dialog's time not read); the war is declared the first day the goal stands".to_string(),
        }
    ));
    rows.push(r);
    Ok(rows)
}

/// The game's justification days for this declaration's goal, from the last dialog preview.
fn jdays(state: &State, key: &str) -> Option<i64> {
    let prefix = format!("route:jdays:{key}:");
    state
        .done
        .keys()
        .find_map(|k| k.strip_prefix(prefix.as_str())?.parse().ok())
}

/// Whether the game's diplomacy view toward `target` shows a justification running (its Cancel
/// Justification row, key cancel_war_goal); None when the view is unread.
fn justifying_in_view(tools: &dyn Tools, lease: &str, target: &str) -> Option<bool> {
    let v = tools
        .call(
            "hoi4_diplomacy",
            &json!({"country": target, "lease_token": lease}),
        )
        .ok()?;
    let rows = v["actions"].as_array()?;
    Some(rows.iter().any(|a| {
        a["key"].as_str() == Some("cancel_war_goal")
            || text(&a["action"])
                .to_lowercase()
                .starts_with("cancel justification")
    }))
}

/// What the justify dialog shows for one goal, previewed and cancelled (nothing sent).
struct Look {
    days: Option<i64>,
    pp: Option<f64>,
    send: Option<bool>,
    text: String,
}

/// The number right before `unit` in `text` ("cost you 29.00 Political Power and last 145 days").
fn number_before(text: &str, unit: &str) -> Option<f64> {
    let low = text.to_lowercase();
    let at = low.find(&unit.to_lowercase())?;
    low[..at].split_whitespace().last()?.trim().parse().ok()
}

/// One war goal the dialog offers, previewed on one state (or the whole country).
struct Candidate {
    goal: String,
    state: Option<String>,
    look: Look,
}

/// Every candidate's row and the pick.
struct Choice {
    rows: Vec<Value>,
    pick: Option<Candidate>,
}

/// The names of the target's states the plan aims at (vp_targets, operations' target_state),
/// from the target's states read. Pure apart from the read.
fn aimed_names(plan: &Value, tools: &dyn Tools, target: &str) -> Vec<String> {
    let Ok(read) = tools.call("hoi4_states", &json!({"query": target})) else {
        return Vec::new();
    };
    let aimed: Vec<i64> = list(plan, "vp_targets")
        .iter()
        .filter_map(|v| v["state"].as_i64())
        .chain(
            list(plan, "operations")
                .iter()
                .filter_map(|o| o["target_state"].as_i64()),
        )
        .collect();
    list(&read, "states")
        .iter()
        .filter(|s| s["state_id"].as_i64().is_some_and(|i| aimed.contains(&i)))
        .filter_map(|s| s["name"].as_str().map(str::to_string))
        .collect()
}

/// A state's id by its name in the target's states read.
fn state_id_by_name(tools: &dyn Tools, target: &str, name: &str) -> Option<i64> {
    let read = tools.call("hoi4_states", &json!({"query": target})).ok()?;
    list(&read, "states")
        .iter()
        .find(|s| s["name"].as_str() == Some(name))
        .and_then(|s| s["state_id"].as_i64())
}

/// THE BEST REASON: the dialog's offered war goal types against `target` (previewed without a
/// type), each type's offered states (previewed with the type), and each type on its best state
/// (one the plan aims at, else the lane's own pick, else the first offered) previewed for the
/// game's days and political power. The pick: sendable first, then fewest days, then least
/// political power, then a state the plan aims at. None when the dialog does not open.
fn choose_goal(
    tools: &dyn Tools,
    lease: &str,
    target: &str,
    aimed: &[String],
    fallback: Option<&str>,
) -> Option<Choice> {
    let open = preview_info(tools, lease, target, None, &[])?;
    let types: Vec<String> = open["war_goal_types"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut cands: Vec<Candidate> = Vec::new();
    let mut rows = Vec::new();
    for goal in types.iter().take(8) {
        let Some(info) = preview_info(tools, lease, target, Some(goal), &[]) else {
            rows.push(json!({"war_goal": goal, "why": "the preview did not open"}));
            continue;
        };
        let offered: Vec<String> = info["states_offered"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let state = if offered.is_empty() {
            None
        } else {
            aimed
                .iter()
                .find(|a| offered.contains(a))
                .or_else(|| fallback.and_then(|f| offered.iter().find(|o| o.as_str() == f)))
                .or(offered.first())
                .cloned()
        };
        let look = match &state {
            Some(st) => {
                preview_info(tools, lease, target, Some(goal), &[st.as_str()]).map(|i| look_of(&i))
            }
            None => Some(look_of(&info)),
        };
        let Some(look) = look else {
            rows.push(json!({"war_goal": goal, "state": state, "why": "the preview did not open"}));
            continue;
        };
        rows.push(json!({"war_goal": goal, "state": state, "states_offered": offered.len(), "days": look.days,
            "political_power": look.pp, "send_enabled": look.send, "text": look.text}));
        cands.push(Candidate {
            goal: goal.clone(),
            state,
            look,
        });
    }
    let rank = |c: &Candidate| {
        (
            c.look.send == Some(false),
            c.look.days.unwrap_or(i64::MAX),
            (c.look.pp.unwrap_or(f64::MAX) * 100.0) as i64,
            !c.state.as_ref().is_some_and(|s| aimed.contains(s)),
        )
    };
    cands.sort_by_key(rank);
    Some(Choice {
        rows,
        pick: cands.into_iter().next(),
    })
}

/// The justify dialog previewed (hoi4_diplomacy with `action`, nothing sent): its dialog_info,
/// None when it did not open.
fn preview_info(
    tools: &dyn Tools,
    lease: &str,
    target: &str,
    goal: Option<&str>,
    states: &[&str],
) -> Option<Value> {
    let mut args = json!({"country": target, "action": "justify_war_goal", "lease_token": lease});
    if let Some(g) = goal {
        args["war_goal"] = json!(g);
        args["states"] = json!(states);
    }
    let v = tools.call("hoi4_diplomacy", &args).ok()?;
    (v["previewed"] == json!(true)).then(|| v["dialog_info"].clone())
}

/// What a previewed dialog says: its days and political power (the description line: "War goal
/// will cost you 29.00 Political Power and last 145 days") and whether it may be sent.
fn look_of(info: &Value) -> Look {
    let text = info["texts"]["description"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| info["texts"].to_string());
    Look {
        days: number_before(&text, "days").map(|d| d.round() as i64),
        pp: number_before(&text, "political power"),
        send: info["send_enabled"].as_bool(),
        text,
    }
}

#[cfg(test)]
#[path = "plan_affairs_route_tests.rs"]
mod tests;
