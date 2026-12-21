//! The events lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.

use super::*;

/// Option text reduced for matching: colour codes, icons and $vars$ dropped, lower case, accents
/// folded, punctuation as spaces.
pub(super) fn option_words(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            '£' | '$' => {
                for n in chars.by_ref() {
                    if n == c {
                        break;
                    }
                }
            }
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    plain(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The index of the option named `wanted`: its text (or `name`/`key`/`text` when hoi4_events
/// lists objects) equal after `option_words`, else the one option that contains it.
pub(super) fn option_index(options: &[Value], wanted: &str) -> Option<usize> {
    let want = option_words(wanted);
    if want.is_empty() {
        return None;
    }
    let names: Vec<Vec<String>> = options
        .iter()
        .map(|o| match o {
            Value::String(s) => vec![option_words(s)],
            other => ["name", "key", "text"]
                .iter()
                .filter_map(|k| other[*k].as_str())
                .map(option_words)
                .collect(),
        })
        .collect();
    if let Some(i) = names.iter().position(|n| n.contains(&want)) {
        return Some(i);
    }
    let partial: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.iter().any(|t| t.contains(&want)))
        .map(|(i, _)| i)
        .collect();
    match partial.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// The open events as a stack, from the refused answers' own words (`event_covered` names the
/// windows over the one refused; the list order is not the stacking order, i18b).
#[derive(Debug, Default, PartialEq)]
pub(super) struct EventStack {
    /// indices into the open list in the order their turns come: an event named as lying over
    /// another first, then the rest listed last first, then those whose answer was refused
    pub(crate) order: Vec<usize>,
    /// events whose answer was refused as covered by an event still open: not sent again until
    /// it is answered (s7m: answers under germany_mefo_bills sent ten times in
    /// three game days)
    pub(crate) covered: HashSet<String>,
    /// an event named as lying over a covered one (and not itself covered) -> the event under it
    pub(crate) lies_over: HashMap<String, String>,
}

/// The open event ids a refusal's words name (exact ids, never a prefix: news.6 is not news.60).
pub(super) fn named_events<'a>(cause: &str, open: &'a [String], except: &str) -> Vec<&'a String> {
    let words: HashSet<&str> = cause
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-'))
        .map(|w| w.trim_matches('.'))
        .filter(|w| !w.is_empty())
        .collect();
    open.iter()
        .filter(|o| o.as_str() != except && words.contains(o.as_str()))
        .collect()
}

/// [`EventStack`] of the open events `open` (list order) from the ledger's refused answers;
/// pure.
pub(super) fn event_stack(
    open: &[String],
    failed_run: &HashMap<String, (u32, String)>,
) -> EventStack {
    let mut stack = EventStack::default();
    let mut under: Vec<(String, String)> = Vec::new();
    for key in open {
        let prefix = format!("hoi4_event_choose {{\"event\":{}", json!(key));
        for (k, (_, cause)) in failed_run {
            if !k.starts_with(&prefix) || !cause.contains("event_covered") {
                continue;
            }
            for over in named_events(cause, open, key) {
                stack.covered.insert(key.clone());
                under.push((over.clone(), key.clone()));
            }
        }
    }
    under.sort();
    for (over, key) in under {
        // an event covered in its turn (two windows each naming the other, or a chain) stays
        // where it is: the one over it goes first, and a pair that blocks itself is woken
        // through `event_stuck`
        if !stack.covered.contains(&over) {
            stack.lies_over.entry(over).or_insert(key);
        }
    }
    let refused = |key: &str| {
        let prefix = format!("hoi4_event_choose {{\"event\":{}", json!(key));
        failed_run.keys().any(|k| k.starts_with(&prefix))
    };
    let mut order: Vec<usize> = (0..open.len()).rev().collect();
    order.sort_by_key(|&i| (!stack.lies_over.contains_key(&open[i]), refused(&open[i])));
    stack.order = order;
    stack
}

/// HOLDS END AND WAKE: an event open more than EVENT_STUCK_DAYS whose answer the game refused,
/// or that waits under another window, wakes the player once, with the last refusal: the
/// executor itself never sits on it in silence (bu193fd: country_capitulated.0 was held for
/// good after two refusals, germany.55 refused as covered; film179: GER_inner_circle.01 and
/// AUS_political_events.59 each refused naming the other, 13 game days). An event that closed is
/// forgotten.
pub(super) fn event_stuck(state: &mut State, open: &[String], stack: &EventStack, now: GameHour) {
    const TOLD: &str = "evstuck ";
    state.done.retain(|k, _| {
        k.strip_prefix(TOLD)
            .is_none_or(|e| open.iter().any(|o| o == e))
    });
    for key in open {
        let Some(first) = state.seen.get(key).copied() else {
            continue;
        };
        if now.saturating_sub(first) <= EVENT_STUCK_DAYS * DAY {
            continue;
        }
        let prefix = format!("hoi4_event_choose {{\"event\":{}", json!(key));
        let last = state
            .failed_run
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, (n, cause))| format!("{n} refusal(s), the last: {cause}"))
            .next();
        if last.is_none() && !stack.covered.contains(key) {
            continue;
        }
        let told = format!("{TOLD}{key}");
        if state.done.contains_key(&told) {
            continue;
        }
        state.done.insert(told, now);
        let days = now.saturating_sub(first) / DAY;
        let why = last.unwrap_or_else(|| "it waits under another event window".to_string());
        state.gave_up.push(json!({"code": "wake_player", "rule": "event_stuck",
            "reason": format!("event_stuck:{key}"),
            "message": format!("event {key} has stood open {days} game days and the executor's answer did not take ({why}); every order under its window waits. Answer it (hoi4_event_choose) or name its option in the plan (event_rules / event_options)"),
            "evidence": {"event": key, "open_days": days, "last_refusal": why}}));
    }
}

/// The option the plan names for an open event without a condition: `event_options` by its key,
/// else `event_prefix_options` for a whole family ({"DOD_": "last"} or an index).
/// The model's reply to a handed event before anything was measured this run, real seconds
/// (s1pol: germany.14 polled at 1611.9 s, the model's verified answer at 1628.7 s).
pub(super) const PLAYER_REPLY_PRIOR_SECS: f64 = 17.0;

/// The game hours a choice event the plan does not decide waits for the model: its slowest
/// reply (`reply_secs`) at the measured pace (`hours_per_sec`), at least one game hour, never
/// more than the plan's `patience`; an unmeasured pace (a paused game moves no hour) keeps the
/// patience. Pure.
pub(super) fn model_deadline(patience: GameHour, reply_secs: f64, hours_per_sec: f64) -> GameHour {
    if hours_per_sec <= 0.0 {
        return patience;
    }
    ((reply_secs * hours_per_sec).ceil() as GameHour)
        .max(1)
        .min(patience)
}

/// An open event's choice by value: each shown option's effects (`option_effects` of the events
/// read, from the game's scripts) priced by the one value model (crate::pick_value) for this
/// country (`economy`: hoi4_economy). `complete` is true when every option is priced: nothing
/// is left for a judgement, the value decides at once. An unpriced option is UNKNOWN and is never
/// chosen over the game's own timeout option (0) on a guess: when option 0 is unpriced, another
/// option is taken only when its priced value is above zero. None when no option is priced.
pub(super) struct ValuedOption {
    pub index: u64,
    pub complete: bool,
    pub why: String,
}

pub(super) fn option_by_value(plan: &Value, top: &Value, economy: &Value) -> Option<ValuedOption> {
    let effects = list(top, "option_effects");
    if effects.len() < 2 || effects.iter().all(Value::is_null) {
        return None;
    }
    let ctx = crate::pick_value::Ctx::from_reads(economy, None, plan);
    let names = list(top, "option_keys");
    let valued: Vec<Option<(f64, Vec<String>)>> = effects
        .iter()
        .map(|e| {
            if e.is_null() {
                return None;
            }
            crate::pick_value::value(e, &ctx, plan).map(|(v, terms, _)| (v, terms))
        })
        .collect();
    let best = valued
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.as_ref().map(|(x, _)| (i, *x)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let complete = valued.iter().all(Option::is_some);
    let index = if valued[0].is_none() && best.1 <= 0.0 {
        0
    } else {
        best.0
    };
    let shown: Vec<String> = valued
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let name = names
                .get(i)
                .and_then(Value::as_str)
                .map_or_else(|| i.to_string(), str::to_string);
            match v {
                Some((x, terms)) => format!(
                    "{name} {x:+.1} ({})",
                    terms.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                ),
                None => {
                    let named = crate::pick_value::named(&effects[i]);
                    format!(
                        "{name} UNKNOWN (unpriced: {})",
                        if named.is_empty() {
                            "nothing read".to_string()
                        } else {
                            named.into_iter().take(4).collect::<Vec<_>>().join(", ")
                        }
                    )
                }
            }
        })
        .collect();
    Some(ValuedOption {
        index: index as u64,
        complete,
        why: format!(
            " (by value in factory-years over {:.0} days: {}{})",
            ctx.horizon_days,
            shown.join("; "),
            if index == 0 && best.0 != 0 {
                "; option 0 kept: it is unpriced and no priced option gains"
            } else {
                ""
            }
        ),
    })
}

pub(super) fn planned_option(plan: &Value, key: &str, top: &Value) -> Option<u64> {
    // an index the open event does not have is no choice (c9, live1206b: the host set
    // news.234 to option 2 on a window of one option; sent as given it could only be refused):
    // the plan's other choices, else the game's own (the caller's fallback)
    let listed = list(top, "options").len();
    let valid = |i: u64| listed == 0 || (i as usize) < listed;
    plan["event_options"][key]
        .as_u64()
        .filter(|i| valid(*i))
        .or_else(|| {
            plan["event_prefix_options"]
                .as_object()?
                .iter()
                .find_map(|(prefix, v)| {
                    key.starts_with(prefix.as_str()).then(|| {
                        if v == "last" {
                            listed.saturating_sub(1) as u64
                        } else {
                            v.as_u64().filter(|i| valid(*i)).unwrap_or(0)
                        }
                    })
                })
        })
}

/// Save rounds of `end_save`: each refused round answers the events then open (an answer can open
/// the next event of a chain), the last one only reports.
pub(super) const END_SAVE_ROUNDS: usize = 4;

/// T155-4: the save that closes a leg or a segment, with the events in the way
/// answered by the executor's own rule. The game refuses its Save while an event window is open
/// (events_open), and a leg's close pauses the game first, so an event the executor would have
/// answered after `wait_events_days` never lapses. Each refused round reads the open events and
/// answers each once, listed last first as the tick does: the plan's `event_rules` (an option by
/// its name; an unknown condition falls back), then `event_options` / `event_prefix_options`; an
/// event with neither is never answered by a default for the save's sake: it is left to the events
/// lane and the save waits for it. Then the save is tried again. A save
/// still refused after END_SAVE_ROUNDS is the typed error `end_save_refused` naming every refusal
/// and every answer: never a silent success, and the caller knows the continue file still names
/// the last save the game wrote itself (an autosave).
pub fn end_save(
    state: &mut State,
    tools: &dyn Tools,
    plan_path: &Path,
    lease: &str,
    request_id: &str,
) -> Result<Value> {
    let plan = read_plan(plan_path)?;
    let now = game_hour(state, tools);
    let mut answered: Vec<Value> = Vec::new();
    let mut refusals: Vec<String> = Vec::new();
    for round in 1..=END_SAVE_ROUNDS {
        let args = json!({"request_id": format!("{request_id}-save{round}"), "lease_token": lease});
        let e = match tools.call("hoi4_save", &args) {
            Ok(mut saved) => {
                saved["save_rounds"] = json!(round);
                saved["events_answered"] = json!(answered);
                if !refusals.is_empty() {
                    saved["refused_before"] = json!(refusals);
                }
                return Ok(saved);
            }
            Err(e) => e,
        };
        refusals.push(format!("{}: {}", e.code, e.message));
        if e.code != "events_open" || round == END_SAVE_ROUNDS {
            continue;
        }
        let events = tools.call("hoi4_events", &json!({}))?;
        for top in list(&events, "events").iter().rev() {
            let key = text(&top["event"]).to_string();
            if key.is_empty() || answered.iter().any(|a| a["event"] == json!(key)) {
                continue;
            }
            let (option, how) = match event_rule_choice(state, tools, &plan, &key, top, now) {
                Some(Some((i, how))) => (i, how),
                ruled => match planned_option(&plan, &key, top) {
                    Some(i) => (i, " (the plan's event_options)".to_string()),
                    // MULTIPLAYER AND ONE OWNER: an event is answered by its owner's choice (the
                    // plan's rule or option), never by a default for the save's sake: it is left
                    // to the events lane's own turn and the save waits for it (end_save_refused
                    // names it)
                    None => {
                        answered.push(json!({"event": key, "option": null, "ok": false,
                            "result": if ruled.is_some() { "the plan's rule could not be judged: left to the events lane" } else { "no choice of its owner: left to the events lane" }}));
                        continue;
                    }
                },
            };
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_event_choose",
                json!({"event": key, "option": option}),
                "ev",
            )?;
            answered.push(json!({"event": key, "option": option, "how": how.trim(),
                "ok": ok, "result": why}));
        }
    }
    Err(Error::new(
        "end_save_refused",
        format!(
            "The end save was refused {} times: {}. Events answered: {}. No save was written by \
             this call: the game's continue file still names the last save it wrote itself (an \
             autosave), so a continue from it is not this leg's end",
            refusals.len(),
            refusals.join(" | "),
            if answered.is_empty() {
                "none".to_string()
            } else {
                answered
                    .iter()
                    .map(|a| {
                        format!(
                            "{} option {} ({})",
                            text(&a["event"]),
                            a["option"],
                            text(&a["result"])
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
    ))
}

/// 1. `event_rules` for the open event: None when no rule decides (event_options and the
///    defaults do), Some(None) when a rule's condition reads unknown (the event waits), else the
///    option index and how it was chosen.
pub(super) fn event_rule_choice(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    key: &str,
    top: &Value,
    now: GameHour,
) -> Option<Option<(u64, String)>> {
    // Each shown option answers to its text and to its script name (`option_keys`).
    let named: Vec<Value> = list(top, "options")
        .iter()
        .enumerate()
        .map(|(i, option)| match top["option_keys"][i].as_str() {
            Some(key) => json!({"text": text_or(option), "key": key}),
            None => option.clone(),
        })
        .collect();
    let options = named.as_slice();
    for rule in list(plan, "event_rules") {
        if text(&rule["event"]) != key {
            continue;
        }
        let condition = if rule["when"].is_null() {
            &rule["condition"]
        } else {
            &rule["when"]
        };
        let truth = if condition.is_null() {
            Truth::True
        } else {
            judge(state, tools, condition, now)
        };
        let name = match truth {
            Truth::True => text(&rule["option_name"]),
            Truth::False => match rule["else_option_name"].as_str() {
                Some(other) => other,
                None => continue,
            },
            Truth::Unknown => return Some(None),
        };
        if let Some(i) = option_index(options, name) {
            return Some(Some((i as u64, format!(" (event_rules '{name}')"))));
        }
        if let Some((fallback, i)) = rule["fallback_option_name"]
            .as_str()
            .and_then(|f| Some((f, option_index(options, f)?)))
        {
            return Some(Some((
                i as u64,
                format!(" (event_rules fallback '{fallback}'; '{name}' not offered)"),
            )));
        }
        if let Some(i) = rule["fallback_index"]
            .as_u64()
            .filter(|i| (*i as usize) < options.len())
        {
            return Some(Some((
                i,
                format!(" (event_rules fallback_index; '{name}' not offered)"),
            )));
        }
        let offered: Vec<String> = options.iter().map(text_or).collect();
        state
            .strategy
            .unknown
            .entry(format!("event_rules {key}"))
            .or_insert_with(|| {
                format!("option '{name}' is not among {offered:?}; event_options decides")
            });
        return None;
    }
    None
}

/// The single `stop_on_date` pause: `hoi4_time paused:true` under its own request id,
/// skipped when the overview already says paused. The outcome text is final: a refused
/// or uncertain pause is reported and never retried under a new id.
pub(super) fn date_stop_pause(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    pause: bool,
) -> String {
    if !pause {
        return "not requested (stop_on_date_pause false)".into();
    }
    if tools
        .call("hoi4_overview", &json!({}))
        .is_ok_and(|overview| overview["paused"] == json!(true))
    {
        return "already paused".into();
    }
    // The server's own date watcher shares the journal: if it fired or is
    // sending the pause right now, report that instead of a second pause.
    if let Ok(watcher) = tools.call("hoi4_date_stop", &json!({})) {
        let outcome = watcher["outcome"].as_str().unwrap_or("");
        if watcher["fired"] == json!(true) && !outcome.is_empty() {
            return format!("{outcome} (server date watcher)");
        }
        if watcher["in_flight"] == json!(true) {
            return "pause in flight (server date watcher); not re-issued".into();
        }
    }
    match state.act(tools, lease, "hoi4_time", json!({"paused": true}), "sd") {
        Ok((true, _)) => "paused".into(),
        Ok((false, why)) => format!("pause refused ({why}); not retried"),
        Err(e) if e.code == "action_uncertain" => {
            format!("pause uncertain ({}); not retried", e.message)
        }
        Err(e) => format!("pause failed ({}: {}); not retried", e.code, e.message),
    }
}
