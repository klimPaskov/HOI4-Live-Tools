//! The decisions lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// builder 272 (pr6b, 1938.09-1939.03: the decisions panel opened 12 times, one take; 243's
/// doubling wait, 230's 14-day re-read and the situation key reopened it whenever political
/// power crossed a row's cost or a focus changed): after a read, each pending decision is held by
/// what alone can make it takeable, judged from that read and the game's scripts
/// (`hoi4_decisions_list` facts), and the panel is opened again only when one of those inputs
/// moved. No wait of its own: time reopens nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DecisionsGate {
    /// The pending decisions of the read; a new one reads at once.
    pub(crate) pending: Vec<String>,
    /// Per pending decision: what reopens the panel for it.
    pub(crate) rows: Vec<(String, GateRow)>,
    /// The game's decisions alert at the read (a newly lit one may offer anything).
    pub(crate) alert: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GateRow {
    /// Offered and enabled, short of the political power it costs: read once the power pays.
    Power(f64),
    /// Waits for the inputs named (signal, its value at the read): read once one moved.
    Inputs(Vec<(String, String)>),
    /// Its own timer runs (`days_remove` / `days_re_enable` of its script): read once it ended.
    Until(GameHour),
    /// Absent, and nothing that can show it changes during play (its `visible` reads only fixed
    /// inputs, or it fired once and is gone): no read for it.
    Never,
}

/// The windowless signals a decision's trigger inputs move with. A flag set by a script, a date
/// or anything unclassified moves with a focus done, a war or the game's own decisions alert;
/// states are watched by their owner and controller. Pure.
pub(super) fn gate_signals(inputs: &[&Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for i in inputs {
        let states: Vec<String> = list(i, "states")
            .iter()
            .filter_map(Value::as_i64)
            .map(|n| n.to_string())
            .collect();
        for class in strings(i, "classes") {
            match class.as_str() {
                "focus" => add("focus".into()),
                "war" => add("war".into()),
                "territory" if !states.is_empty() => add(format!("states:{}", states.join(","))),
                "power" => {}
                _ => {
                    add("focus".into());
                    add("war".into());
                    add("alert".into());
                }
            }
        }
    }
    out
}

/// The value of one gate signal now, read without the panel.
pub(super) fn gate_signal(state: &State, tools: &dyn Tools, signal: &str) -> String {
    let overview = || tools.call("hoi4_overview", &json!({})).ok();
    match signal {
        "focus" => overview()
            .map(|o| text(&o["focus"]["key"]).to_string())
            .unwrap_or_default(),
        "war" => state.war_active.to_string(),
        "power" => plan_manage::political_power(tools)
            .map(|p| format!("{:.0}", p.floor()))
            .unwrap_or_default(),
        "alert" => state
            .manage
            .alert_since
            .contains_key("decisions_available")
            .to_string(),
        _ => {
            let Some(ids) = signal.strip_prefix("states:") else {
                return String::new();
            };
            let ids: Vec<i64> = ids.split(',').filter_map(|i| i.parse().ok()).collect();
            let me = overview()
                .map(|o| text(&o["player"]).to_string())
                .unwrap_or_default();
            let mut rows: Vec<String> = tools
                .call("hoi4_states", &json!({"query": me, "ids": ids}))
                .ok()
                .map(|r| {
                    list(&r, "states")
                        .iter()
                        .map(|s| {
                            format!(
                                "{}:{}/{}",
                                s["state_id"],
                                text(&s["owner"]),
                                text(&s["controller"])
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            rows.sort();
            rows.join(",")
        }
    }
}

/// What reopens the panel for each pending decision, from a read and its script facts.
pub(super) fn decisions_gate(
    state: &State,
    tools: &dyn Tools,
    offered: &Value,
    pending: &[String],
    now: GameHour,
) -> DecisionsGate {
    let mut rows = Vec::new();
    for p in pending {
        let facts = &offered["facts"][p.as_str()];
        let known = facts["found"] == json!(true);
        let row = list(offered, "decisions")
            .iter()
            .filter(|d| text(&d["decision"]) == p.as_str())
            .min_by_key(|d| d["active_timer"].as_bool().unwrap_or(false));
        let unknown = || vec!["focus".to_string(), "war".into(), "alert".into()];
        let signals = match row {
            // absent: only what its `visible` reads can show it; a decision that fires once may
            // be gone for good (taken), which no read can tell from hidden
            None if known => gate_signals(&[&facts["visible"]]),
            None => unknown(),
            Some(d) if d["active_timer"] == json!(true) => {
                let days = facts["days_remove"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .max(facts["days_re_enable"].as_f64().unwrap_or(0.0));
                if days > 0.0 {
                    rows.push((
                        p.clone(),
                        GateRow::Until(now + (days * DAY as f64) as GameHour),
                    ));
                    continue;
                }
                unknown()
            }
            Some(d) if d["enabled"] == json!(true) => match d["cost"].as_f64() {
                Some(cost) => {
                    rows.push((p.clone(), GateRow::Power(cost)));
                    continue;
                }
                // C12: drawn enabled, its cost unread, and a take refused: the power it may be
                // short of is an input that moves (before: only focus, war and the alert, none
                // of which moved, and the take was never sent again)
                None if state.done.keys().any(|k| {
                    k.starts_with(&format!("decfail:{p}#"))
                        || k.starts_with(&format!("decfail:{p}@"))
                }) =>
                {
                    let mut s = unknown();
                    s.push("power".into());
                    s
                }
                None => unknown(),
            },
            // offered, not enabled: what its `available` reads
            Some(_) if known => {
                let s = gate_signals(&[&facts["available"]]);
                if s.is_empty() {
                    unknown()
                } else {
                    s
                }
            }
            Some(_) => unknown(),
        };
        if signals.is_empty() {
            rows.push((p.clone(), GateRow::Never));
            continue;
        }
        let values = signals
            .into_iter()
            .map(|s| {
                let v = gate_signal(state, tools, &s);
                (s, v)
            })
            .collect();
        rows.push((p.clone(), GateRow::Inputs(values)));
    }
    DecisionsGate {
        pending: pending.to_vec(),
        rows,
        alert: state.manage.alert_since.contains_key("decisions_available"),
    }
}

/// A decision newly wanted by the plan, judged without the panel from the facts an earlier read
/// brought (`manage.decisions_facts`): one its scripts always show (no `visible` input that moves)
/// whose `available` reads only the states it names, while one of those states is not controlled
/// by this country, cannot be taken: it joins the gate held by those states instead of opening
/// the panel; so does one the last read showed offered and enabled while the power is short of
/// its cost. Anything else is read. Returns whether it joined.
pub(super) fn decisions_gate_admit(
    state: &mut State,
    tools: &dyn Tools,
    key: &str,
    pp: Option<f64>,
) -> bool {
    // offered and enabled at the last read, short of its cost now: held by the power
    let short_of = state.manage.decisions_seen.as_ref().and_then(|(_, seen)| {
        list(seen, "decisions")
            .iter()
            .find(|d| {
                text(&d["decision"]) == key
                    && d["enabled"] == json!(true)
                    && d["active_timer"] != json!(true)
            })
            .and_then(|d| d["cost"].as_f64())
            .filter(|cost| pp.is_some_and(|pp| pp + 1e-6 < *cost))
    });
    if let (Some(cost), Some(gate)) = (short_of, state.manage.decisions_gate.as_mut()) {
        gate.pending.push(key.to_string());
        gate.rows.retain(|(k, _)| k != key);
        gate.rows.push((key.to_string(), GateRow::Power(cost)));
        return true;
    }
    let facts = state.manage.decisions_facts[key].clone();
    if facts["found"] != json!(true) || !strings(&facts["visible"], "classes").is_empty() {
        return false;
    }
    let available = &facts["available"];
    if strings(available, "classes") != vec!["territory".to_string()]
        || list(available, "states").is_empty()
    {
        return false;
    }
    let signals = gate_signals(&[available]);
    let [signal] = signals.as_slice() else {
        return false;
    };
    let value = gate_signal(state, tools, signal);
    let me = tools
        .call("hoi4_overview", &json!({}))
        .ok()
        .map(|o| text(&o["player"]).to_string())
        .unwrap_or_default();
    let named = list(available, "states").len();
    let mine = value
        .split(',')
        .filter(|r| !me.is_empty() && r.ends_with(&format!("/{me}")))
        .count();
    if value.is_empty() || mine >= named {
        return false;
    }
    let Some(gate) = state.manage.decisions_gate.as_mut() else {
        return false;
    };
    gate.pending.push(key.to_string());
    gate.rows.retain(|(k, _)| k != key);
    gate.rows.push((
        key.to_string(),
        GateRow::Inputs(vec![(signal.clone(), value)]),
    ));
    true
}

/// Why the panel must be read again for `pending`, None while every input that could make a
/// pending decision takeable reads as at the last read.
pub(super) fn decisions_gate_opens(
    state: &State,
    tools: &dyn Tools,
    gate: &DecisionsGate,
    pending: &[String],
    pp: Option<f64>,
    now: GameHour,
) -> Option<String> {
    if let Some(new) = pending.iter().find(|p| !gate.pending.contains(p)) {
        return Some(format!("{new} is newly wanted by the plan"));
    }
    let alert_lit = state.manage.alert_since.contains_key("decisions_available") && !gate.alert;
    for (key, row) in gate.rows.iter().filter(|(k, _)| pending.contains(k)) {
        match row {
            GateRow::Never => {}
            GateRow::Power(cost) => {
                if pp.is_none_or(|pp| pp + 1e-6 >= *cost) {
                    return Some(format!("political power pays {key} ({cost:.0})"));
                }
            }
            GateRow::Until(at) => {
                if now >= *at {
                    return Some(format!("{key}'s own timer has run out"));
                }
            }
            GateRow::Inputs(values) => {
                for (signal, was) in values {
                    let moved = if signal == "alert" {
                        alert_lit
                    } else {
                        gate_signal(state, tools, signal) != *was
                    };
                    if moved {
                        return Some(format!("{key}: its input {signal} changed"));
                    }
                }
            }
        }
    }
    None
}

/// C12: a take the game did not apply, of a decision drawn enabled with its cost unread: the
/// gate's row for it waits for the political power too (the value at the refusal), so the
/// panel is read again once the power rose.
pub(super) fn gate_waits_for_power(state: &mut State, key: &str, pp: Option<f64>) {
    let Some(pp) = pp else {
        return;
    };
    let Some(gate) = state.manage.decisions_gate.as_mut() else {
        return;
    };
    for (_, row) in gate.rows.iter_mut().filter(|(k, _)| k == key) {
        if let GateRow::Inputs(v) = row {
            v.retain(|(s, _)| s != "power");
            v.push(("power".to_string(), format!("{:.0}", pp.floor())));
        }
    }
}

/// The gate's standing as a note: what each pending decision waits for.
pub(super) fn decisions_gate_note(gate: &DecisionsGate, pending: &[String]) -> String {
    gate.rows
        .iter()
        .filter(|(k, _)| pending.contains(k))
        .map(|(k, r)| match r {
            GateRow::Never => format!("{k} (absent; nothing that shows it changes in play)"),
            GateRow::Power(c) => format!("{k} (offered; waits for {c:.0} political power)"),
            GateRow::Until(_) => format!("{k} (its own timer runs)"),
            GateRow::Inputs(v) => format!(
                "{k} (waits for {})",
                v.iter()
                    .map(|(s, _)| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether the plan forbids a decision (`decision_rules` with "never": true): no path takes it.
pub fn decision_forbidden(plan: &Value, decision: &str) -> bool {
    list(plan, "decision_rules")
        .iter()
        .any(|r| r["never"] == json!(true) && text(&r["decision"]) == decision)
}

/// 5. Decisions: `decision_rules` in plan order (when enabled by the game and `when` holds; the
///    row of `target`; at most `max` successful takes), then the plain `decisions` list. Nothing
///    a never-take rule names is ever taken. The decisions panel is opened only when something
///    could be taken.
pub(super) fn decisions_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let wanted: Vec<String> = strings(plan, "decisions")
        .into_iter()
        .filter(|d| !decision_forbidden(plan, d))
        .collect();
    // (rule id, decision, target, successful takes so far, skip key)
    let mut rules: Vec<(String, String, Option<String>, usize, String)> = Vec::new();
    for (index, rule) in list(plan, "decision_rules").iter().enumerate() {
        let key = text(&rule["decision"]).to_string();
        if key.is_empty() || rule["never"] == json!(true) || decision_forbidden(plan, &key) {
            continue;
        }
        let id = item_id(rule).unwrap_or_else(|| format!("{index}:{key}"));
        let target = match &rule["target"] {
            Value::String(t) if !t.trim().is_empty() => Some(t.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        let prefix = format!("decrule:{id}#");
        let taken = state.done.keys().filter(|k| k.starts_with(&prefix)).count();
        if rule["max"].as_u64().is_some_and(|max| taken as u64 >= max) {
            continue;
        }
        let skip = target
            .as_ref()
            .map_or_else(|| key.clone(), |t| format!("{key}@{t}"));
        if state.skipped(now, "dec", &skip) {
            continue;
        }
        if !rule["when"].is_null() && !judge(state, tools, &rule["when"], now).is_true() {
            continue;
        }
        rules.push((id, key, target, taken, skip));
    }
    if wanted.is_empty() && rules.is_empty() {
        // Nothing wanted now: the offered decisions are read only to name what is deliberately
        // left (the decisions_available alert's written reason; pr2 kept it open 753 days with
        // none) and to take one by value. builder 243 (pr193a: the panel opened 12 times in 1936,
        // once a month, with nothing taken in any of those passes): the panel is opened only when
        // the power above the plan's reserve could buy something and what offers a decision moved
        // since the last such read (a war, the game's own alert); otherwise the alert's reason is
        // written from the plan and the last read, with no window.
        let alert = state.manage.alert_since.contains_key("decisions_available");
        let idle_situation = format!("war:{}|alert:{alert}", state.war_active);
        let budget = plan_manage::political_power(tools).map(|pp| {
            let (reserve, _) = plan_manage::politics_reserve(state, tools, plan, now);
            pp - reserve
        });
        let moved = state.manage.decisions_idle_situation.as_deref() != Some(&idle_situation);
        let read_now = alert
            && moved
            && budget.is_some_and(|b| b > 0.0)
            && !state.skipped(now, "decnote", "x");
        if alert && !read_now {
            let waiting = list(plan, "decision_rules")
                .iter()
                .filter(|r| r["never"] != json!(true))
                .count();
            let why = if budget.is_some_and(|b| b > 0.0) {
                "no war began or ended and the game's decisions alert did not change since its last read".to_string()
            } else {
                format!(
                    "political power {} above the plan's reserve buys nothing by value",
                    budget.map_or("unread".to_string(), |b| format!("{b:.0}"))
                )
            };
            // the last read's verdicts (and the offers to the player) stand as the reason
            match state.manage.decisions_seen.clone() {
                Some((_, seen)) => {
                    let line = format!(
                        "{}; the panel is not reopened: {why}",
                        decisions_left_note(plan, &seen, &[])
                    );
                    plan_manage::note(state, "decisions", line);
                    offer_unwanted_decisions(state, plan, &seen, &[], now);
                }
                None => plan_manage::note(
                    state,
                    "decisions",
                    format!(
                        "the plan takes no decision now ({waiting} rule(s) wait for their own when); the panel is not opened: {why}"
                    ),
                ),
            }
        }
        if read_now {
            state.skip(now, "decnote", "x", DAY);
            state.manage.decisions_idle_situation = Some(idle_situation);
            if let Ok(mut offered) =
                tools.call("hoi4_decisions_list", &json!({"lease_token": lease}))
            {
                judge_decisions(state, tools, plan, &mut offered, &[], now);
                state.manage.decisions_seen = Some((now, offered.clone()));
                let line = format!(
                    "decisions panel read: the game's decisions alert or the war changed since the last read and {} political power above the plan's reserve could buy one; {}",
                    budget.map_or("unread".to_string(), |b| format!("{b:.0}")),
                    decisions_left_note(plan, &offered, &[])
                );
                plan_manage::note(state, "decisions", line);
                offer_unwanted_decisions(state, plan, &offered, &[], now);
            }
        }
        return take_by_value(state, tools, plan, lease, &[], now);
    }
    let pending: Vec<String> = rules
        .iter()
        .map(|r| r.1.clone())
        .chain(wanted.iter().cloned())
        .collect();
    // THE PANEL IS NOT REOPENED FOR NOTHING (film169: 489 reads for rules whose decisions the
    // game did not offer; pr6b: 12 reads, one take): after a read the panel opens again only when
    // an input that could make a pending decision takeable moved (builder 272, DecisionsGate)
    let pp_now = plan_manage::political_power(tools);
    if state.manage.decisions_gate.is_some() {
        for key in &pending {
            let known = state
                .manage
                .decisions_gate
                .as_ref()
                .is_some_and(|g| g.pending.contains(key));
            if !known && !decisions_gate_admit(state, tools, key, pp_now) {
                break;
            }
        }
    }
    let opens = state
        .manage
        .decisions_gate
        .as_ref()
        .map(|g| decisions_gate_opens(state, tools, g, &pending, pp_now, now));
    if let (Some(None), Some((_, seen))) = (&opens, state.manage.decisions_seen.clone()) {
        let gate = state.manage.decisions_gate.clone().unwrap_or_default();
        let line = format!(
            "{}; the panel is not reopened: nothing that could make a pending decision takeable moved since its last read: {}",
            decisions_left_note(plan, &seen, &pending),
            decisions_gate_note(&gate, &pending)
        );
        plan_manage::note(state, "decisions", line);
        return take_by_value(state, tools, plan, lease, &pending, now);
    }
    // why the panel is read, carried in the rule's own note (the one the decisions_available
    // omission exports): pr8b's 1939.01.01 read for a newly wanted decision left its reason in a
    // separate note no snapshot carried (builder 284B)
    let read_why = match &opens {
        Some(Some(why)) => why.clone(),
        _ => "no earlier read in this run to judge the pending decisions from".to_string(),
    };
    // facts for every decision the plan names (pending first), kept for judging a decision
    // the plan wants later without the panel
    let mut named: Vec<String> = pending.clone();
    for r in list(plan, "decision_rules") {
        let key = text(&r["decision"]).to_string();
        if !key.is_empty() && r["never"] != json!(true) && !named.contains(&key) {
            named.push(key);
        }
    }
    named.truncate(64);
    let mut offered = tools.call(
        "hoi4_decisions_list",
        &json!({"lease_token": lease, "facts": named}),
    )?;
    if let Some(new) = offered["facts"].as_object() {
        if !state.manage.decisions_facts.is_object() {
            state.manage.decisions_facts = json!({});
        }
        if let Some(all) = state.manage.decisions_facts.as_object_mut() {
            all.extend(new.clone());
        }
    }
    let gate = decisions_gate(state, tools, &offered, &pending, now);
    let shows = decisions_gate_note(&gate, &pending);
    state.manage.decisions_gate = Some(gate);
    judge_decisions(state, tools, plan, &mut offered, &pending, now);
    state.manage.decisions_seen = Some((now, offered.clone()));
    let line = format!(
        "decisions panel read: {read_why}; it shows {shows}; {}",
        decisions_left_note(plan, &offered, &pending)
    );
    plan_manage::note(state, "decisions", line);
    offer_unwanted_decisions(state, plan, &offered, &pending, now);
    // A decision the country cannot afford yet waits for the political power: the game draws
    // it enabled and a click does nothing (g17c: three refusals in nine days, then taken).
    let pp = plan_manage::political_power(tools);
    let affordable = |d: &Value| match (d["cost"].as_f64(), pp) {
        (Some(cost), Some(pp)) => pp + 1e-6 >= cost,
        _ => true,
    };
    let ready = |d: &Value| {
        d["enabled"] == json!(true)
            && !d["active_timer"].as_bool().unwrap_or(false)
            && affordable(d)
    };
    for (id, key, target, taken, skip) in rules {
        let names = |d: &Value, word: &str| text(&d["title"]).to_lowercase().contains(word);
        let wanted_row = |d: &&Value, name: Option<&str>| {
            text(&d["decision"]) == key
                && ready(d)
                && target.as_ref().is_none_or(|t| {
                    names(d, &t.to_lowercase()) || name.is_some_and(|n| names(d, n))
                })
        };
        let rows = list(&offered, "decisions");
        // a target is a tag; the row's title carries the country's name ("Netherlands", not
        // HOL): p65a's GER_operational_planning waited 28 days on a target no title named
        let found = rows.iter().any(|d| wanted_row(&d, None))
            || (target.is_some()
                && rows.iter().any(|d| text(&d["decision"]) == key)
                && target
                    .as_deref()
                    .and_then(|t| plan_affairs::country_name(tools, t))
                    .is_some_and(|n| rows.iter().any(|d| wanted_row(&d, Some(&n)))));
        if !found {
            continue;
        }
        let mut args = json!({"decision": key});
        if let Some(t) = &target {
            args["target"] = json!(t);
        }
        let (ok, why) = state.act(tools, lease, "hoi4_decision_take", args, "dr")?;
        let on = target.map_or_else(String::new, |t| format!(" on {t}"));
        let rest = decision_rest_at(state, &skip, ok, now, pp);
        state.skip(now, "dec", &skip, rest);
        if ok {
            state
                .done
                .insert(format!("decrule:{id}#{}", taken + 1), now);
        } else {
            decision_refused_note(state, &key, &on, &skip, &why, rest);
            gate_waits_for_power(state, &key, pp);
        }
        return Ok(Some(format!("decision {key}{on} (rule {id}): {ok} {why}")));
    }
    for d in list(&offered, "decisions") {
        let key = text(&d["decision"]);
        if wanted.iter().any(|w| w == key) && ready(d) && !state.skipped(now, "dec", key) {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_decision_take",
                json!({"decision": key}),
                "de",
            )?;
            let rest = decision_rest_at(state, key, ok, now, pp);
            state.skip(now, "dec", key, rest);
            if !ok {
                let key = key.to_string();
                decision_refused_note(state, &key, "", &key, &why, rest);
                gate_waits_for_power(state, &key, pp);
            }
            return Ok(Some(format!("decision {key}: {ok} {why}")));
        }
    }
    take_by_value(state, tools, plan, lease, &pending, now)
}

/// Every offered decision no plan entry names, judged by its value (crate::pick_value: the
/// decision's own modifier, days and effects from the running game's scripts, weighed in
/// factory-years for this country, `value.weights` of the plan first), written into the read as
/// `value`, `value_terms`, `unvalued` and `verdict`: `take` (worth something), `left_by_value`
/// (worth nothing or less: the reason is its terms), `judgement` (nothing in it valued: the
/// player's call, see [`offer_unwanted_decisions`]), `left_after_offer` (a judgement the player
/// did not take within the grace). The omission row and the standing order read the verdicts
/// from `decisions_seen` (engineer 94's missing piece: g92b offered and left the same decisions
/// 154 days).
pub(super) fn judge_decisions(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    offered: &mut Value,
    planned: &[String],
    now: GameHour,
) {
    let judged = |d: &Value| {
        let key = text(&d["decision"]);
        !key.is_empty() && !planned.iter().any(|p| p == key) && !decision_forbidden(plan, key)
    };
    if !list(offered, "decisions").iter().any(&judged) {
        return;
    }
    // the country the value is judged for, read only when something is to be judged
    let economy = tools.call("hoi4_economy", &json!({})).unwrap_or_default();
    let slots = tools
        .call("hoi4_research", &json!({}))
        .ok()
        .map(|r| list(&r, "slots").len() as f64);
    let ctx = crate::pick_value::Ctx::from_reads(&economy, slots, plan);
    let offer_over = state
        .done
        .get("decoffer")
        .is_some_and(|since| now.saturating_sub(*since) >= plan_xp::HOLD_GRACE);
    let Some(rows) = offered["decisions"].as_array_mut() else {
        return;
    };
    for d in rows {
        if !judged(&*d) {
            continue;
        }
        let verdict = match crate::pick_value::value(&d["effects"], &ctx, plan) {
            Some((v, terms, unvalued)) => {
                let shown = (v * 10.0).round() / 10.0;
                d["value"] = json!(shown);
                d["value_terms"] = json!(terms);
                d["unvalued"] = json!(unvalued);
                // judged on the value as shown: one that reads +0.0 is worth nothing
                if shown > 0.0 {
                    "take"
                } else {
                    "left_by_value"
                }
            }
            None if offer_over => "left_after_offer",
            None => "judgement",
        };
        d["verdict"] = json!(verdict);
    }
}

/// The decision of most value per political power among the last read's `take` verdicts that
/// the power above the plan's reserve pays now (the reserve: the plan's own picks that can be
/// bought now, plan_manage::politics_reserve), taken with hoi4_decision_take. The read is the
/// decisions step's own, at most a month old; a take that does not hold rests as any decision.
pub(super) fn take_by_value(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    pending: &[String],
    now: GameHour,
) -> Result<Option<String>> {
    let Some((at, read)) = state.manage.decisions_seen.clone() else {
        return Ok(None);
    };
    if now.saturating_sub(at) > 31 * DAY || state.skipped(now, "decvalue", "x") {
        return Ok(None);
    }
    let candidates: Vec<(String, f64, f64, String)> = list(&read, "decisions")
        .iter()
        .filter(|d| {
            d["verdict"] == json!("take")
                && d["enabled"] == json!(true)
                && !d["active_timer"].as_bool().unwrap_or(false)
        })
        .filter_map(|d| {
            let key = text(&d["decision"]).to_string();
            let cost = d["cost"].as_f64()?;
            let value = d["value"].as_f64()?;
            let terms = strings(d, "value_terms").join(", ");
            (!pending.contains(&key)).then_some((key, cost, value, terms))
        })
        .filter(|(k, _, _, _)| !state.skipped(now, "dec", k))
        .collect();
    if candidates.is_empty() {
        return Ok(None);
    }
    let Some(pp) = plan_manage::political_power(tools) else {
        return Ok(None);
    };
    let (reserve, _) = plan_manage::politics_reserve(state, tools, plan, now);
    let budget = pp - reserve;
    let best = candidates
        .iter()
        .filter(|(_, cost, _, _)| *cost <= budget + 1e-6)
        .max_by(|a, b| (a.2 / a.1.max(1.0)).total_cmp(&(b.2 / b.1.max(1.0))))
        .cloned();
    let Some((key, cost, value, terms)) = best else {
        // the power is short of every one worth taking: it is looked at again once a game day
        state.skip(now, "decvalue", "x", DAY);
        let cheapest = candidates.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        plan_manage::note(
            state,
            "decisions_value",
            format!(
                "worth taking when the power pays: {} (cheapest {cheapest:.0}; {budget:.0} free above the plan's reserve {reserve:.0})",
                candidates
                    .iter()
                    .map(|c| format!("{} ({:.0} power, value {:+.1})", c.0, c.1, c.2))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
        return Ok(None);
    };
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_decision_take",
        json!({"decision": key}),
        "dv",
    )?;
    let rest = decision_rest_at(state, &key, ok, now, Some(pp));
    state.skip(now, "dec", &key, rest);
    if !ok {
        decision_refused_note(state, &key, "", &key, &why, rest);
    }
    // the next turn reads the panel again: the take changed what is enabled
    state.skip(now, "decnote", "x", 0);
    state.manage.decisions_idle_situation = None;
    let line = format!(
        "decision {key} by value: {value:+.1} factory-years for {cost:.0} political power ({terms}): {ok} {why}"
    );
    plan_manage::note(state, "decisions_value", line.clone());
    Ok(Some(line))
}

/// How long a decision rests after a take (game hours): 30 days once taken; after a take that
/// did not hold, 3 game days, doubled for each failure in a row (3, 6, 12, 24, 48). A take whose
/// read-back shows no change is the same order meeting the same cause: sent every 3 days, the
/// targeted GER_operational_planning on France failed five times in a row and the alert stayed
/// open 158 days (t1939n, 27 Nov 2026).
///
/// With the political power at the take (`pp`): a refusal after the power
/// rose since the last refusal met a changed fact (C12: a decision whose cost the panel does
/// not show, refused while the power was short), so it rests the first period again rather
/// than double (doubling, the take of 30 power rested 3, 6, 12 days and missed the day the
/// power paid). The power stays a fact that changes daily, so the take still goes at most once
/// a period.
pub(super) fn decision_rest_at(
    state: &mut State,
    skip: &str,
    ok: bool,
    now: GameHour,
    pp: Option<f64>,
) -> GameHour {
    let prefix = format!("decfail:{skip}#");
    let power_key = format!("decpp:{skip}");
    let fails = state.done.keys().filter(|k| k.starts_with(&prefix)).count();
    if ok {
        state.done.retain(|k, _| !k.starts_with(&prefix));
        state.done.remove(&power_key);
        return 30 * DAY;
    }
    let now_pp = pp.map(|p| p.floor() as GameHour);
    let rose = match (now_pp, state.done.get(&power_key)) {
        (Some(p), Some(was)) => p > *was,
        _ => false,
    };
    if let Some(p) = now_pp {
        state.done.insert(power_key, p);
    }
    if rose {
        state.done.retain(|k, _| !k.starts_with(&prefix));
        state.done.insert(format!("{prefix}1"), now);
        return 3 * DAY;
    }
    state.done.insert(format!("{prefix}{}", fails + 1), now);
    (3 * DAY) << fails.min(4)
}

/// The decisions lane's note after a take that did not hold: the decision, the game's or the
/// tool's reason, how often in a row and how long it rests (the alert's row quotes it).
pub(super) fn decision_refused_note(
    state: &mut State,
    key: &str,
    on: &str,
    skip: &str,
    why: &str,
    rest: GameHour,
) {
    let prefix = format!("decfail:{skip}#");
    let fails = state.done.keys().filter(|k| k.starts_with(&prefix)).count();
    let before = plan_manage::note_of(state, "decisions")
        .map(|n| n.split("; not taken: ").next().unwrap_or(n).to_string())
        .unwrap_or_default();
    let mut line = format!(
        "not taken: {key}{on} {fails} time(s) in a row ({}); rests {} game days",
        why.chars().take(160).collect::<String>(),
        rest / DAY
    );
    if fails >= 3 {
        line.push_str(
            ": the same take keeps showing no change, so the order or its read-back is wrong for \
             this decision (a targeted row goes by the mouse; its cost may not be political power)",
        );
    }
    let text = if before.is_empty() {
        line
    } else {
        format!("{before}; {line}")
    };
    plan_manage::note(state, "decisions", text);
}

/// `learned`: skills the player learned on panels no typed tool knows (a mod's mechanics) join
/// routine play: each rule runs its skill with hoi4_skill_run when `when` holds, at most `max`
/// successful runs and at most once every `every_days` game days (default 7). One run per tick.
pub(super) fn learned_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    for (index, rule) in list(plan, "learned").iter().enumerate() {
        let skill = text(&rule["skill"]).to_string();
        if skill.is_empty() {
            continue;
        }
        let id = item_id(rule).unwrap_or_else(|| format!("{index}:{skill}"));
        let prefix = format!("learned:{id}#");
        let runs = state.done.keys().filter(|k| k.starts_with(&prefix)).count();
        if rule["max"].as_u64().is_some_and(|max| runs as u64 >= max) {
            continue;
        }
        if state.skipped(now, "learned", &id) {
            continue;
        }
        if !rule["when"].is_null() && !judge(state, tools, &rule["when"], now).is_true() {
            continue;
        }
        let mut args = json!({"name": skill});
        if rule["args"].is_object() {
            args["args"] = rule["args"].clone();
        }
        if rule["confirm_irreversible"] == json!(true) {
            args["confirm_irreversible"] = json!(true);
        }
        let (ok, why) = state.act(tools, lease, "hoi4_skill_run", args, "ls")?;
        let every = rule["every_days"].as_u64().unwrap_or(7).clamp(1, 365) as GameHour;
        state.skip(now, "learned", &id, if ok { every * DAY } else { 3 * DAY });
        if ok {
            state.done.insert(format!("learned:{id}#{}", runs + 1), now);
        }
        return Ok(Some(format!(
            "learned skill {skill} (rule {id}): {ok} {why}"
        )));
    }
    Ok(None)
}

/// The enabled decisions no plan entry wants or forbids are a judgement, not a lane choice: while
/// the game's decisions_available or political_power_unspent alert stands open they go to the
/// player as one item with the game's options (key, title, cost) and a deadline of the hold
/// grace. The executor reads no value for a decision's effects (modifiers, scripted effects and
/// variables differ by country and mod), so past the deadline they stand as left and the note
/// says the player chose none: the open alert then carries a reason, never a quiet turn
/// (g92a, 27 Nov 2026: decisions_available open 148 days, "deliberately not taken", nobody asked).
pub(super) fn offer_unwanted_decisions(
    state: &mut State,
    plan: &Value,
    offered: &Value,
    pending: &[String],
    now: GameHour,
) {
    let open = ["decisions_available", "political_power_unspent"]
        .iter()
        .any(|k| state.manage.alert_since.contains_key(*k));
    let mut options: Vec<Value> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for d in list(offered, "decisions") {
        let key = text(&d["decision"]).to_string();
        if d["enabled"] != json!(true)
            || d["active_timer"].as_bool().unwrap_or(false)
            || key.is_empty()
            || pending.contains(&key)
            || keys.contains(&key)
            || decision_forbidden(plan, &key)
            // a decision judged by value is the lane's to take or leave, not the player's
            || d["value"].is_number()
        {
            continue;
        }
        keys.push(key.clone());
        options.push(
            json!({"decision": key, "title": d["title"], "cost": d["cost"],
            "unvalued": d["effects"]["unread"]}),
        );
    }
    if !open || options.is_empty() {
        state.done.remove("decoffer");
        return;
    }
    let since = *state.done.entry("decoffer".into()).or_insert(now);
    let shown = keys
        .iter()
        .zip(&options)
        .take(12)
        .map(|(k, o)| match o["cost"].as_f64() {
            Some(c) => format!("{k} ({c:.0} political power)"),
            None => k.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let left = (since + plan_xp::HOLD_GRACE).saturating_sub(now);
    let line = if left > 0 {
        plan_manage::offer_player(
            state,
            plan,
            now,
            "decisions_offer",
            "decisions_unwanted",
            format!(
                "the player's choice, {} more day(s): decisions the plan neither takes nor forbids: {shown}; take one (hoi4_decision_take) or name it in decisions or a never rule",
                (left + DAY - 1) / DAY
            ),
            json!({"rule": "decisions", "options": options,
                   "deadline_days": (left + DAY - 1) / DAY}),
        );
        format!(
            "offered to the player, {} more day(s)",
            (left + DAY - 1) / DAY
        )
    } else {
        let line = format!(
            "left: offered to the player {} day(s) ago and none chosen; the executor reads no value for a decision's effects: {shown}",
            (now - since) / DAY
        );
        plan_manage::note(state, "decisions_offer", line.clone());
        line
    };
    // the alert row quotes the decisions note: it carries the offer's state
    let base = plan_manage::note_of(state, "decisions")
        .unwrap_or_default()
        .to_string();
    plan_manage::note(state, "decisions", format!("{base}; {line}"));
}

/// The decisions the game offers now that no plan entry wants, named as deliberately not taken
/// (with the plan's reason where a never-rule gives one), and the wanted ones still waiting.
pub(super) fn decisions_left_note(plan: &Value, offered: &Value, pending: &[String]) -> String {
    let mut left: Vec<String> = Vec::new();
    let mut never: Vec<String> = Vec::new();
    let mut by_value: Vec<String> = Vec::new();
    let mut worth: Vec<String> = Vec::new();
    for d in list(offered, "decisions") {
        if d["enabled"] != json!(true) || d["active_timer"].as_bool().unwrap_or(false) {
            continue;
        }
        let key = text(&d["decision"]).to_string();
        if key.is_empty() || pending.contains(&key) || left.contains(&key) || never.contains(&key) {
            continue;
        }
        if decision_forbidden(plan, &key) {
            never.push(key);
        } else if d["verdict"] == json!("left_by_value") {
            by_value.push(format!(
                "{key} (value {}: {})",
                d["value"],
                strings(d, "value_terms").join(", ")
            ));
        } else if d["verdict"] == json!("take") {
            worth.push(key);
        } else {
            left.push(key);
        }
    }
    let mut parts = Vec::new();
    if !pending.is_empty() {
        parts.push(format!(
            "wanted, waiting for the game or its rule: {}",
            pending.join(", ")
        ));
    }
    if !never.is_empty() {
        parts.push(format!("never-take rules: {}", never.join(", ")));
    }
    if !worth.is_empty() {
        parts.push(format!(
            "worth taking by value, taken when the power above the plan's reserve pays: {}",
            worth.join(", ")
        ));
    }
    if !by_value.is_empty() {
        parts.push(format!(
            "left by value (worth zero or less in factory-years for this country): {}",
            by_value.join("; ")
        ));
    }
    if !left.is_empty() {
        let shown: Vec<&String> = left.iter().take(12).collect();
        parts.push(format!(
            "enabled, no plan entry, no value read from their effects (the player's judgement): {}{}",
            shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            if left.len() > 12 { format!(" and {} more", left.len() - 12) } else { String::new() }
        ));
    }
    if parts.is_empty() {
        "no enabled decision is open".to_string()
    } else if left.is_empty() && worth.is_empty() {
        // builder 235 (A14): every enabled decision has the plan's verdict (wanted and waiting,
        // a never rule, or worth zero or less): the alert stands by the plan's choice
        format!(
            "every enabled decision is {}: {}",
            plan_manage::LEFT_BY_PLAN,
            parts.join("; ")
        )
    } else {
        parts.join("; ")
    }
}
