//! The research lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// A research slot `research_waits` holds now (see `held_research_slots`).
pub(super) struct HeldSlot {
    pub(crate) index: usize,
    pub(crate) slot: usize,
    pub(crate) tech: Option<String>,
    pub(crate) target: String,
    pub(crate) why: String,
    pub(crate) days_held: i64,
    pub(crate) days_max: i64,
    /// The juggle: the technology the held slot runs while it waits (its progress is kept when
    /// it is switched out), and whether the slot runs it now.
    pub(crate) fill: Option<String>,
    pub(crate) filled: bool,
}

/// The idle slots the plan's `research_waits` hold now. A wait is over (for good) when its
/// technology is researched or running, its date has come, or it held its slot `days` (default
/// the 30 days the game banks for an empty slot).
pub(super) fn held_research_slots(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    slots: &[Option<String>],
    done: &HashSet<String>,
    busy: &HashSet<String>,
) -> Vec<HeldSlot> {
    let mut out: Vec<HeldSlot> = Vec::new();
    for (index, w) in list(plan, "research_waits").iter().enumerate() {
        let over = format!("rwait:{index}:over");
        if state.done.contains_key(&over) {
            continue;
        }
        let tech = w["tech"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(String::from);
        let date = w["date"].as_str().and_then(date_hour);
        if tech.is_none() && date.is_none() {
            continue;
        }
        if tech
            .as_ref()
            .is_some_and(|t| done.contains(t) || busy.contains(t))
            || date.is_some_and(|d| now >= d)
        {
            state.done.insert(over, now);
            continue;
        }
        let fill = w["fill"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(String::from);
        let running_fill = fill
            .as_ref()
            .and_then(|f| slots.iter().position(|s| s.as_ref() == Some(f)));
        let slot = match w["slot"].as_u64() {
            Some(s) => s as usize,
            None => match running_fill.or_else(|| slots.iter().rposition(Option::is_none)) {
                Some(s) => s,
                None => continue,
            },
        };
        let filled = fill.is_some() && slots.get(slot).and_then(|s| s.as_ref()) == fill.as_ref();
        if (!filled && slots.get(slot).is_none_or(Option::is_some))
            || out.iter().any(|h| h.slot == slot)
        {
            continue;
        }
        let since = *state.done.entry(format!("rwait:{index}")).or_insert(now);
        let days_max = w["days"].as_f64().map_or(30, |d| d.ceil() as i64);
        // a filled slot banks nothing: the days bound only an empty slot
        if !filled && now - since > days_max * DAY {
            state.done.insert(over, now);
            continue;
        }
        out.push(HeldSlot {
            index,
            slot,
            target: tech
                .clone()
                .or_else(|| w["date"].as_str().map(String::from))
                .unwrap_or_default(),
            tech,
            why: text(&w["why"]).to_string(),
            days_held: (now - since) / DAY,
            days_max,
            fill,
            filled,
        });
    }
    out
}

/// The juggle's switch: a held slot that runs its filler (`research_waits[].fill`) is switched to
/// the technology it waits for the moment that one can start (replace: the filler's progress is
/// kept by the game and it resumes through the plan's order later). Reads the startable list only
/// while a filler runs.
pub(super) fn research_juggle_swap(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    slots: &[Option<String>],
) -> Result<Option<String>> {
    let busy: HashSet<String> = slots.iter().flatten().cloned().collect();
    let held: Vec<HeldSlot> = held_research_slots(state, plan, now, slots, &HashSet::new(), &busy)
        .into_iter()
        .filter(|h| h.filled && h.tech.is_some())
        .collect();
    if held.is_empty() {
        return Ok(None);
    }
    let Some(startable) = tools
        .call("hoi4_technology_list", &json!({"available": true}))
        .ok()
        .filter(|v| v["available_only"] == json!(true))
        .map(|v| {
            strings(&v, "technologies")
                .into_iter()
                .collect::<HashSet<String>>()
        })
    else {
        return Ok(None);
    };
    for h in held {
        let tech = h.tech.clone().unwrap_or_default();
        if !startable.contains(&tech) || state.skipped(now, "tech", &tech) {
            continue;
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_research_start",
            json!({"technology": tech, "slot": h.slot, "replace": true}),
            "rj",
        )?;
        if ok {
            state.done.insert(format!("rwait:{}:over", h.index), now);
        } else {
            state.skip(now, "tech", &tech, DAY);
        }
        let fill = h.fill.clone().unwrap_or_default();
        state.stages.research = Some((
            format!(
                "research: slot {} switched from {fill} to {tech} ({}): {ok}",
                h.slot, h.why
            ),
            false,
        ));
        return Ok(Some(format!(
            "research {tech} slot {} (switched from the filler {fill}, its progress kept): {ok} {why}",
            h.slot
        )));
    }
    Ok(None)
}

/// The research lane: [`research_lane`] once per empty slot in the same turn.
pub(super) fn research_lane_filled(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // C7 (the responsive game: three empty slots filled one a turn stood idle 24, 72 and 96 of
    // 288 h): every empty slot is filled in the same turn, one start after another, while each
    // start is taken (bounded by the slots there are)
    let mut lines: Vec<String> = Vec::new();
    for _ in 0..16 {
        state.done.remove(RESEARCH_FILLED);
        let line = research_lane(state, tools, plan, lease, now)?;
        let filled = state.done.remove(RESEARCH_FILLED).is_some();
        lines.extend(line);
        if !filled {
            break;
        }
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// The research lane's mark of a start the game took in this pass (another empty slot is
/// filled at once).
pub(super) const RESEARCH_FILLED: &str = "research:filled";

/// Research (a lane): an idle slot gets the plan's next startable technology, else the in-time
/// fallback; a slot `research_waits` names is held for its technology.
pub(super) fn research_lane(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // one writer per pool: the core's research lane owns the slots while the core is on
    if crate::exec_owner_lanes::owned_by_core(plan, "research") {
        return Ok(None);
    }
    let research = tools.call("hoi4_research", &json!({"limit": 1}))?;
    let slots: Vec<Option<String>> = list(&research, "slots")
        .iter()
        .map(|s| s["researching"].as_str().map(String::from))
        .collect();
    if let Some(line) = research_juggle_swap(state, tools, plan, lease, now, &slots)? {
        return Ok(Some(line));
    }
    if slots.iter().any(Option::is_none) {
        let idle_slots = slots.iter().filter(|s| s.is_none()).count();
        let mut done: HashSet<String> = HashSet::new();
        let mut offset = 0;
        loop {
            let page = tools.call("hoi4_research", &json!({"offset": offset, "limit": 100}))?;
            done.extend(
                list(&page, "researched")
                    .iter()
                    .filter_map(|t| t["id"].as_str().map(String::from)),
            );
            match page["next_offset"].as_u64() {
                Some(next) if next > offset => offset = next,
                _ => break,
            }
        }
        plan_manage::research_read(state, done.len(), now);
        let done_sig = {
            let mut d: Vec<&String> = done.iter().collect();
            d.sort();
            crate::owners::signature(&d)
        };
        let busy: HashSet<String> = slots.iter().flatten().cloned().collect();
        let year = game_year(now);
        // Techs startable now (prerequisites done, from the game files); None when the server
        // cannot say (then every key is tried as before).
        // with what each tech grants and what leads to the plan's research targets (the
        // research owner's valuation, crate::owners::tech_value)
        let goals = crate::owners::tech_goals(plan);
        let available_args = if goals.is_empty() {
            json!({"available": true})
        } else {
            json!({"available": true, "toward": goals})
        };
        let available = tools
            .call("hoi4_technology_list", &available_args)
            .ok()
            .filter(|v| v["available_only"] == json!(true));
        let startable: Option<HashSet<String>> = available
            .as_ref()
            .map(|v| strings(v, "technologies").into_iter().collect());
        let start_year = |t: &str| -> Option<i64> {
            available
                .as_ref()
                .and_then(|v| v["start_years"][t].as_i64())
        };
        // `research_waits`: an idle slot the plan holds for a named technology (a bonus about to
        // land, a tech that opens on a date) stays empty for it, at most its `days` (else the
        // banked days); the technology starts there the moment it can
        let held = held_research_slots(state, plan, now, &slots, &done, &busy);
        let Some(empty) = slots
            .iter()
            .enumerate()
            .position(|(i, s)| s.is_none() && !held.iter().any(|h| h.slot == i))
        else {
            // the idle held slot (a filled one runs its filler and is not this branch's)
            let Some(h) = held.iter().find(|h| !h.filled) else {
                return Ok(None);
            };
            if let Some(tech) = h
                .tech
                .as_ref()
                .filter(|t| startable.as_ref().is_some_and(|s| s.contains(*t)))
            {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_research_start",
                    json!({"technology": tech, "slot": h.slot}),
                    "rw",
                )?;
                if ok {
                    state.done.insert(format!("rwait:{}:over", h.index), now);
                }
                state.stages.research = Some((
                    format!(
                        "research: started {tech} in slot {} held for it: {ok}",
                        h.slot
                    ),
                    false,
                ));
                return Ok(Some(format!(
                    "research {tech} slot {} (the slot research_waits held for it): {ok} {why}",
                    h.slot
                )));
            }
            // the juggle: the held slot runs its filler until the target can start
            if let Some(fill) = h.fill.as_ref().filter(|f| {
                !h.filled
                    && !done.contains(*f)
                    && !busy.contains(*f)
                    && startable.as_ref().is_none_or(|s| s.contains(*f))
            }) {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_research_start",
                    json!({"technology": fill, "slot": h.slot}),
                    "rw",
                )?;
                state.stages.research = Some((
                    format!(
                        "research: slot {} runs {fill} while it waits for {} ({}): {ok}",
                        h.slot, h.target, h.why
                    ),
                    false,
                ));
                return Ok(Some(format!(
                    "research {fill} slot {} (filler while it waits for {}): {ok} {why}",
                    h.slot, h.target
                )));
            }
            state.stages.research = Some((
                format!(
                    "research: slot {} held for {} ({}), {} of {} days",
                    h.slot, h.target, h.why, h.days_held, h.days_max
                ),
                false,
            ));
            return Ok(None);
        };
        // `research_path`: [{"year":1936,"techs":[...]}, ...] in order; an entry counts from its
        // year on (the plan's forward view: industry first, nothing ahead of its time).
        let mut priority: Vec<String> = Vec::new();
        if let Some(path) = plan["research_path"].as_array() {
            for step in path {
                let due = match step["not_before"].as_str().and_then(date_hour) {
                    Some(at) if year.is_some() => now >= at,
                    _ => year.is_none_or(|y| step["year"].as_i64().unwrap_or(0) <= y),
                };
                if due {
                    priority.extend(strings(step, "techs"));
                }
            }
        }
        priority.extend(strings(plan, "research_priority"));
        // an active research bonus puts the techs it speeds first (plan_affairs.rs)
        plan_affairs::bonus_first(state, tools, plan, now, available.as_ref(), &mut priority);
        let open: Vec<&String> = priority
            .iter()
            .filter(|t| !done.contains(*t) && !busy.contains(*t))
            .filter(|t| startable.as_ref().is_none_or(|s| s.contains(*t)))
            .collect();
        let waiting = open
            .iter()
            .filter(|t| state.skipped(now, "tech", t))
            .count();
        let candidates: Vec<String> = open
            .into_iter()
            .filter(|t| !state.skipped(now, "tech", t))
            .take(3)
            .cloned()
            .collect();
        let mut refused: Vec<String> = Vec::new();
        for tech in candidates {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_research_start",
                json!({"technology": tech, "slot": empty}),
                "rs",
            )?;
            if ok {
                state.stages.research = Some((
                    format!(
                        "research: started {tech} slot {empty} ({idle_slots} slot(s) were idle)"
                    ),
                    false,
                ));
                if idle_slots > 1 {
                    state.done.insert(RESEARCH_FILLED.to_string(), now);
                }
                return Ok(Some(format!("research {tech} slot {empty}")));
            }
            state.skip(
                now,
                "tech",
                &tech,
                tech_skip(&why, skip_hours(plan, "tech", 3 * DAY)),
            );
            refused.push(format!("{tech}:{}", why.split(':').next().unwrap_or("")));
            // the next candidate goes into the same slot only when the game refused this one by
            // its rules; after a try whose effect is unknown (not applied yet, a read-back) the
            // slot is read again next tick (g115a, 28 Nov 2026: radio read NotApplied, the game
            // took it a frame later, and the next tech into that slot was refused invalid_target)
            if !game_rule_refusal(&refusal_code(&why)) {
                state.stages.research = Some((
                    format!(
                        "research: {tech} slot {empty} not settled ({}); read again next tick",
                        refusal_code(&why)
                    ),
                    false,
                ));
                return Ok(Some(format!("research {tech} slot {empty}: {why}")));
            }
        }
        // Nothing from the priority list is startable: never leave a slot idle.
        // Walk the technology catalog; the game refuses ineligible ones before
        // any input, so a few attempts per tick are cheap. Plans can switch this
        // off ("priority_only") or restrict it to wanted key prefixes/words.
        // Every slot stays busy all campaign (the owner's rule): a plan that switches the
        // fallback off ("research_fallback": false / "priority_only") still gets its own list
        // first, but a slot its list cannot fill takes the fallback rather than idling (pr2,
        // 17 Nov 2026: 1117a set it false with 20 techs for 1936-37; a slot idled for weeks).
        let fallback_on = true;
        let fallback_forced = plan["research_fallback"] == json!(false)
            || plan["research_fallback"] == json!("priority_only");
        let mut prefixes = strings(plan, "research_fallback_prefixes");
        if prefixes.is_empty() {
            // industry first when the plan names no order (key words, not an exclusive list:
            // a tech matching none still comes after them, oldest first)
            prefixes = DEFAULT_FALLBACK_ORDER
                .iter()
                .map(|s| s.to_string())
                .collect();
        }
        let prefixes_given = !strings(plan, "research_fallback_prefixes").is_empty();
        let categories = strings(plan, "research_fallback_categories");
        // Words the fallback never takes (default: ships; a plan sets [] to allow them).
        let exclude: Vec<String> = match plan.get("research_fallback_exclude") {
            Some(v) if v.is_array() => strings(plan, "research_fallback_exclude"),
            _ => [
                "ship",
                "hull",
                "naval",
                "carrier",
                "submarine",
                "destroyer",
                "cruiser",
                "battleship",
                "torpedo",
                "convoy",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        };
        let wanted = |tech: &str| {
            !exclude.iter().any(|x| tech.contains(x.as_str()))
                && ((!prefixes_given && categories.is_empty())
                    || prefixes.iter().any(|p| tech.starts_with(p.as_str()))
                    || categories.iter().any(|c| tech.contains(c.as_str())))
        };
        if fallback_on && startable.is_some() {
            // From the techs startable now, never ahead of their year, in the plan's order of
            // interest (research_fallback_prefixes: industry first in the plans), oldest first.
            let rank = |t: &str| {
                prefixes
                    .iter()
                    .position(|p| {
                        if prefixes_given {
                            t.starts_with(p.as_str())
                        } else {
                            t.contains(p.as_str())
                        }
                    })
                    .unwrap_or(prefixes.len())
            };
            let pool_for = |ahead: i64| -> Vec<String> {
                startable
                    .iter()
                    .flatten()
                    .filter(|t| !busy.contains(*t) && wanted(t) && !state.skipped(now, "tech", t))
                    // a tech the game did not take is held until what was researched changes
                    .filter(|t| !crate::owners::is_held(&state.owner_held, "research", t, done_sig))
                    .filter(|t| match (year, start_year(t)) {
                        (Some(y), Some(sy)) => sy <= y + ahead,
                        _ => true,
                    })
                    .cloned()
                    .collect()
            };
            // in-year techs first; the next year's only when nothing of this year is left
            let mut pool = pool_for(0);
            if pool.is_empty() {
                pool = pool_for(1);
            }
            // the research owner: by value (what the tech grants per research cost, times the
            // stake of the plan's targets, plus what it leads to toward a research target); the
            // plan's own fallback prefixes rank first when it names them; the keyword order and
            // the oldest first only when the read carries no details (an older server)
            let valued: HashMap<String, (f64, String)> = available
                .as_ref()
                .map(|read| {
                    pool.iter()
                        .filter_map(|t| {
                            crate::owners::tech_value(t, read, plan, now).map(|v| (t.clone(), v))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if valued.len() == pool.len() && !pool.is_empty() {
                let given = |t: &str| if prefixes_given { rank(t) } else { 0 };
                pool.sort_by(|a, b| {
                    given(a)
                        .cmp(&given(b))
                        .then(valued[b].0.total_cmp(&valued[a].0))
                        .then(start_year(a).unwrap_or(0).cmp(&start_year(b).unwrap_or(0)))
                        .then(a.cmp(b))
                });
            } else {
                pool.sort_by_key(|t| (rank(t), start_year(t).unwrap_or(0), t.clone()));
            }
            let ranked = pool.clone();
            // the owner tries down its ranking in one turn: a tech the game does not take (or the
            // ledger holds back unsent) gives way to the next at once, so one bad candidate never
            // spends the tick while the slot stays empty (a clean 1939 start: four techs the tree
            // did not take kept the third slot empty 29 days, each refusal taking the tick)
            let mut refused: Vec<String> = Vec::new();
            for tech in pool.into_iter().take(RESEARCH_TRIES) {
                if let Some((v, why)) = valued.get(&tech) {
                    let sv = crate::owners::SlotVerdict {
                        slot: format!("slot:research:{empty}"),
                        verdict: crate::owners::Verdict::Take {
                            choice: crate::owners::ChoiceOut {
                                id: tech.clone(),
                                cause: format!("slot:research:{empty}:{tech}"),
                                data: json!({}),
                            },
                            rank: 1,
                            value: *v,
                            why: format!("{why}; {}", crate::owners::TECH_SCALE),
                        },
                        rejected: ranked
                            .iter()
                            .filter(|t| **t != tech)
                            .take(3)
                            .map(|t| (t.clone(), valued[t].0, "lower value".to_string()))
                            .collect(),
                    };
                    let rec = crate::owners::record(
                        "research",
                        now,
                        &sv,
                        "hoi4_research_start",
                        json!({}),
                    );
                    crate::owners::append_records(state.issues.run_dir(), &[rec]);
                }
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_research_start",
                    json!({"technology": tech, "slot": empty}),
                    "rf",
                )?;
                if ok {
                    state.stages.fallback_used.push(tech.clone());
                    let by = valued.get(&tech).map_or_else(
                        || "plan order".to_string(),
                        |(v, why)| format!("by value {v:.3}: {why}; {}", crate::owners::TECH_SCALE),
                    );
                    state.stages.research = Some((
                        format!(
                            "research: started {tech} slot {empty} (available, in time, {by}{})",
                            if fallback_forced {
                                "; the plan's research_fallback false does not leave a slot idle"
                            } else {
                                ""
                            }
                        ),
                        false,
                    ));
                    if idle_slots > 1 {
                        state.done.insert(RESEARCH_FILLED.to_string(), now);
                    }
                    return Ok(Some(format!("research {tech} slot {empty} (fallback)")));
                }
                state.skip(
                    now,
                    "tech",
                    &tech,
                    tech_skip(&why, skip_hours(plan, "tech_fallback", 7 * DAY)),
                );
                // sent and not taken: held until the researched set changes (never re-sent
                // unchanged); held back unsent by the ledger: simply the next one
                if !why.starts_with("skipped") {
                    state
                        .owner_held
                        .insert(crate::owners::held_key("research", &tech), done_sig);
                    refused.push(format!("{tech}: {why}"));
                }
            }
            if !refused.is_empty() {
                return Ok(Some(format!(
                    "research slot {empty} (fallback): none taken; {}",
                    refused.join("; ")
                )));
            }
        } else if fallback_on && plan["research_blind_catalogue"] == json!(true) {
            // The old catalogue walk (every key tried by input) only on request: without the
            // available list it opened the research tree for techs the game could never take
            // (w24: 26 refusals). A server without the list leaves the slot to the player.
            let mut tried = 0;
            let mut offset = 0;
            'catalog: loop {
                let page = tools.call(
                    "hoi4_technology_list",
                    &json!({"offset": offset, "limit": 100}),
                )?;
                for tech in strings(&page, "technologies") {
                    if done.contains(&tech)
                        || busy.contains(&tech)
                        || !wanted(&tech)
                        || state.skipped(now, "tech", &tech)
                    {
                        continue;
                    }
                    let (ok, _) = state.act(
                        tools,
                        lease,
                        "hoi4_research_start",
                        json!({"technology": tech, "slot": empty}),
                        "rf",
                    )?;
                    if ok {
                        state.stages.fallback_used.push(tech.clone());
                        state.stages.research = Some((
                            format!("research: started {tech} slot {empty} from the catalogue fallback (priority list had nothing startable)"),
                            false,
                        ));
                        return Ok(Some(format!("research {tech} slot {empty} (fallback)")));
                    }
                    state.skip(
                        now,
                        "tech",
                        &tech,
                        skip_hours(plan, "tech_fallback", 7 * DAY),
                    );
                    tried += 1;
                    if tried >= 6 {
                        break 'catalog;
                    }
                }
                match page["next_offset"].as_u64() {
                    Some(next) if next > offset => offset = next,
                    _ => break,
                }
            }
        }
        let fallback = if !fallback_on {
            "catalogue fallback off"
        } else if prefixes.is_empty() && categories.is_empty() {
            "catalogue fallback found nothing startable"
        } else {
            "restricted catalogue fallback found nothing startable"
        };
        state.stages.research = Some((
            format!(
                "research: {idle_slots} slot(s) idle, plan exhausted ({} priority done, {} on skip timer, refused now [{}]; {fallback})",
                priority.iter().filter(|t| done.contains(*t)).count(),
                waiting,
                refused.join(", ")
            ),
            true,
        ));
    } else if !slots.is_empty() {
        state.stages.research =
            Some((format!("research: all {} slot(s) busy", slots.len()), false));
    }
    Ok(None)
}

/// Candidates the research owner tries in one turn before the slot waits for the next turn.
const RESEARCH_TRIES: usize = 8;

#[cfg(test)]
mod owner_lane_tests {
    use super::*;
    use std::cell::RefCell;

    struct Game {
        calls: RefCell<Vec<(String, Value)>>,
        refuse: Vec<&'static str>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push((name.into(), args.clone()));
            if args.get("request_id").is_some() {
                if self
                    .refuse
                    .iter()
                    .any(|r| args["technology"].as_str() == Some(*r))
                {
                    return Err(crate::error::Error::new(
                        "invalid_target",
                        "the game refuses it",
                    ));
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(match name {
                "hoi4_research" => json!({"slots": [{"researching": null}], "researched": []}),
                "hoi4_technology_list" => json!({"available_only": true,
                    "technologies": ["t_small", "t_unlock", "t_path"],
                    "start_years": {"t_small": 1936, "t_unlock": 1936, "t_path": 1936},
                    "details": {
                        "t_small": {"effects": {"x_factor": 0.05}, "enables": [], "research_cost": 1.0},
                        "t_unlock": {"effects": {}, "enables": ["eq_new"], "research_cost": 2.0},
                        "t_path": {"effects": {"y_factor": 0.05}, "enables": [], "research_cost": 1.0}},
                    "toward": {"t_goal": ["t_goal", "t_path"]}}),
                _ => json!({}),
            })
        }
    }
    fn started(g: &Game) -> Vec<String> {
        g.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_research_start" && a.get("request_id").is_some())
            .map(|(_, a)| a["technology"].as_str().unwrap_or("").to_string())
            .collect()
    }
    const NOW: GameHour = 60_787_800;

    #[test]
    fn with_no_plan_row_the_slot_takes_the_tech_of_most_value_per_research_cost() {
        let g = Game {
            calls: RefCell::new(Vec::new()),
            refuse: vec![],
        };
        research_lane(&mut State::default(), &g, &json!({}), "l", NOW).unwrap();
        // an unlock (1 point over cost 2 = 0.5) before 0.05 per day
        assert_eq!(started(&g), vec!["t_unlock"]);
    }

    #[test]
    fn a_research_target_raises_its_path_and_a_refused_tech_gives_way_to_the_next() {
        let plan = json!({"_targets": [{"id": "t_goal_tech", "kind": "research.tech", "weight": 0.9,
            "expect": "1939.6.1", "need": {"tech": "t_goal"}}]});
        let g = Game {
            calls: RefCell::new(Vec::new()),
            refuse: vec![],
        };
        research_lane(&mut State::default(), &g, &plan, "l", NOW).unwrap();
        assert_eq!(started(&g), vec!["t_path"]);
        let asked = g
            .calls
            .borrow()
            .iter()
            .any(|(n, a)| n == "hoi4_technology_list" && a["toward"] == json!(["t_goal"]));
        assert!(asked);
        // the game refuses the path tech: the next by value starts in the same turn, and the
        // refused one is not sent again while it rests
        let g = Game {
            calls: RefCell::new(Vec::new()),
            refuse: vec!["t_path"],
        };
        let mut state = State::default();
        research_lane(&mut state, &g, &plan, "l", NOW).unwrap();
        research_lane(&mut state, &g, &plan, "l", NOW + DAY).unwrap();
        let s = started(&g);
        assert_eq!(s.iter().filter(|t| *t == "t_path").count(), 1, "{s:?}");
        assert!(s.contains(&"t_unlock".to_string()), "{s:?}");
    }
}

/// Replay of a clean 1939 start under a plan with no production, research or construction rows
/// (targets and a focus path only): the fast lanes, tick after tick, must fill every idle pool
/// within the first game day, and no order the game refused is sent a second time unchanged.
#[cfg(test)]
mod skeleton_replay_tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Game {
        slots: RefCell<Vec<Option<String>>>,
        focus: RefCell<Option<String>>,
        building: RefCell<u32>,
        sent: RefCell<Vec<(String, Value, bool)>>,
    }
    // techs the read offers that the tree does not take (as four did in the recorded start)
    const NOT_TAKEN: [&str; 4] = ["t_big_a", "t_big_b", "t_big_c", "t_big_d"];
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if args.get("request_id").is_some() {
                let taken = match name {
                    "hoi4_research_start" => {
                        let t = args["technology"].as_str().unwrap_or("").to_string();
                        let ok = !NOT_TAKEN.contains(&t.as_str());
                        if ok {
                            let i = args["slot"].as_u64().unwrap_or(0) as usize;
                            self.slots.borrow_mut()[i] = Some(t);
                        }
                        ok
                    }
                    "hoi4_focus_start" => {
                        *self.focus.borrow_mut() = args["focus"].as_str().map(String::from);
                        true
                    }
                    "hoi4_construction_add" => {
                        *self.building.borrow_mut() += 1;
                        true
                    }
                    _ => true,
                };
                self.sent
                    .borrow_mut()
                    .push((name.into(), args.clone(), taken));
                return if taken {
                    Ok(json!({"receipt": {"status": "Verified"}}))
                } else {
                    Err(crate::error::Error::new(
                        "action_not_applied",
                        "The action did not reach its target (NotApplied)",
                    ))
                };
            }
            let techs = [
                "t_big_a", "t_big_b", "t_big_c", "t_big_d", "t_1", "t_2", "t_3",
            ];
            Ok(match name {
                "hoi4_research" => json!({
                    "slots": self.slots.borrow().iter().map(|s| json!({"researching": s})).collect::<Vec<_>>(),
                    "researched": [{"id": "t_done"}]}),
                "hoi4_technology_list" => json!({"available_only": true,
                    "technologies": techs,
                    "start_years": techs.iter().map(|t| (t.to_string(), json!(1939))).collect::<serde_json::Map<_, _>>(),
                    "details": techs.iter().map(|t| (t.to_string(), json!({
                        "effects": {"x_factor": if t.starts_with("t_big") { 1.0 } else { 0.05 }},
                        "enables": [], "research_cost": 1.0}))).collect::<serde_json::Map<_, _>>()}),
                "hoi4_economy" => {
                    let idle = 30 - 15 * (*self.building.borrow()).min(2) as i64;
                    json!({"player": "ZZA", "civilian_factories_idle": idle,
                           "civilian_factories_available_for_projects": idle,
                           "construction_projects_queued": *self.building.borrow()})
                }
                "hoi4_wars" => json!({"borders": []}),
                "hoi4_states" => json!({"states": [
                    {"state_id": 1, "owner": "ZZA", "controller": "ZZA", "infrastructure": 5},
                    {"state_id": 2, "owner": "ZZA", "controller": "ZZA", "infrastructure": 3}]}),
                "hoi4_state_slots" => json!({"states": [
                    {"state_id": 1, "free_slots": 4}, {"state_id": 2, "free_slots": 4}]}),
                "hoi4_focus_completed" => {
                    json!({"completed": [], "active_key": *self.focus.borrow()})
                }
                "hoi4_focus_list" => json!({"focuses": [{"key": "f_path"}, {"key": "f_other"}]}),
                "hoi4_focus_available" => {
                    let rows: Vec<Value> = args["focuses"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|k| k.as_str())
                        .map(|k| json!({"focus": k, "state": "available", "days": 70,
                                        "chain": [k], "chain_days": 70, "game": {"can_start": true}}))
                        .collect();
                    json!({"focuses": rows})
                }
                _ => json!({}),
            })
        }
    }

    #[test]
    fn a_plan_with_no_rows_gets_every_pool_filled_on_the_first_day_and_no_refusal_resent() {
        let g = Game::default();
        *g.slots.borrow_mut() = vec![None, None, None];
        let plan = json!({"focus_path": ["f_path"], "manage": {},
            "_targets": [{"id": "t_land", "kind": "force.land", "weight": 0.3, "expect": "1940.5.10"}]});
        let start: GameHour = crate::plan_predicate::date_hour("1939.8.14").unwrap();
        let mut state = State::default();
        // ticks four game hours apart through the first day
        for tick in 0..6 {
            state.sched.begin_tick(start + 4 * tick);
            for _ in 0..8 {
                if fast_lanes_turn(&mut state, &g, &plan, "l", start + 4 * tick)
                    .unwrap()
                    .is_none()
                {
                    break;
                }
            }
        }
        assert!(
            g.slots.borrow().iter().all(Option::is_some),
            "{:?}",
            g.slots.borrow()
        );
        assert_eq!(g.focus.borrow().as_deref(), Some("f_path"));
        assert!(*g.building.borrow() >= 1, "no construction");
        // a refused order is never sent twice unchanged
        let sent = g.sent.borrow();
        for (n, a, taken) in sent.iter().filter(|s| !s.2) {
            let again = sent
                .iter()
                .filter(|(n2, a2, _)| {
                    n2 == n && a2["technology"] == a["technology"] && a2["slot"] == a["slot"]
                })
                .count();
            assert_eq!(again, 1, "{n} {a} sent {again} times (taken {taken})");
        }
    }
}
