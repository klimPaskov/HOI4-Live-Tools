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
        let busy: HashSet<String> = slots.iter().flatten().cloned().collect();
        let year = game_year(now);
        // Techs startable now (prerequisites done, from the game files); None when the server
        // cannot say (then every key is tried as before).
        let available = tools
            .call("hoi4_technology_list", &json!({"available": true}))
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
            pool.sort_by_key(|t| (rank(t), start_year(t).unwrap_or(0), t.clone()));
            for tech in pool.into_iter().take(3) {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_research_start",
                    json!({"technology": tech, "slot": empty}),
                    "rf",
                )?;
                if ok {
                    state.stages.fallback_used.push(tech.clone());
                    state.stages.research = Some((
                        format!(
                            "research: started {tech} slot {empty} (available, in time, plan order{})",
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
                if !game_rule_refusal(&refusal_code(&why)) {
                    return Ok(Some(format!(
                        "research {tech} slot {empty} (fallback): {why}"
                    )));
                }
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

