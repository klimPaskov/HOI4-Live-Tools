//! The special projects lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

pub(super) fn text_or(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), String::from)
}

/// The game hour of an entry's optional "from" date (0 without one or unreadable).
pub(super) fn from_hour(entry: &Value) -> GameHour {
    match entry.get("from") {
        Some(v) if !v.is_null() => crate::alarms::stop_on_date(&json!({"stop_on_date": v}))
            .ok()
            .flatten()
            .map_or(0, |(h, _)| h),
        _ => 0,
    }
}

/// A `remove` entry that a later-dated, reached entry of the same equipment family sizes again
/// is over: the plan closed a start line and opened it again by date. Applied on a later start
/// it closed the very lines the plan's current floors want (s7n, 24 Nov 2026: the 1936 day-0
/// removals closed the fighter, CAS and bomber lines of the 1939 bookmark, the balance re-added
/// them and the next removal closed them again: 22-27 of 75 military factories on no line).
pub(super) fn removal_superseded(plan: &Value, removal: &Value, now: GameHour) -> bool {
    let family = plan_manage::family(text(&removal["equipment"])).to_string();
    let since = from_hour(removal);
    list(plan, "production").iter().any(|e| {
        e["remove"] != json!(true)
            && e["replace"].is_null()
            && e["factories"].as_i64().is_some_and(|f| f > 0)
            && reached(e, now)
            && from_hour(e) > since
            && plan_manage::family(text(&e["equipment"])) == family
    })
}

/// Whether an entry with an optional "from" date ("YYYY.MM.DD") is due at `now`.
pub(super) fn reached(entry: &Value, now: GameHour) -> bool {
    match entry.get("from") {
        None | Some(Value::Null) => true,
        Some(from) => match crate::alarms::stop_on_date(&json!({"stop_on_date": from})) {
            Ok(Some((hour, _))) => now >= hour,
            _ => false,
        },
    }
}

/// The facility of a `special_projects.stop` entry: the one stopped for it before (`stopped`),
/// else the one running its `project`, holding its `scientist`, or its `facility_id`.
pub(super) fn sp_facility<'a>(
    read: &'a Value,
    entry: &Value,
    stopped: Option<i64>,
) -> Option<&'a Value> {
    let facilities = list(read, "facilities");
    if let Some(id) = stopped.or_else(|| entry["facility_id"].as_i64()) {
        return facilities
            .iter()
            .find(|f| f["facility_id"].as_i64() == Some(id));
    }
    if let Some(project) = entry["project"].as_str() {
        return facilities
            .iter()
            .find(|f| f["project"]["key"].as_str() == Some(project));
    }
    let scientist = entry["scientist"].as_str()?;
    facilities
        .iter()
        .find(|f| f["scientist"]["name"].as_str() == Some(scientist))
}

/// The facility a stop entry stopped (kept in the done-memory as `<key>:stopped:<facility id>`).
pub(super) fn sp_stopped(state: &State, key: &str) -> Option<i64> {
    let prefix = format!("{key}:stopped:");
    state
        .done
        .keys()
        .find_map(|k| k.strip_prefix(&prefix).and_then(|id| id.parse().ok()))
}

/// Completions seen between two special-project reads (the `project_done:<key>` atom): a project
/// that ran unstopped in a facility at the last read (`sprun:<key>`) and now runs nowhere is done
/// (`spdone:<key>`) when the visible pool no longer lists it; one still listed went back to the
/// pool (stopped, or its facility lost) and is not counted. A project that is stopping is not
/// remembered as running.
pub(super) fn sp_completions(state: &mut State, sp: &Value, now: GameHour) {
    let running: HashMap<String, bool> = list(sp, "facilities")
        .iter()
        .filter_map(|f| {
            let p = &f["project"];
            p["key"]
                .as_str()
                .map(|k| (k.to_string(), p["stopping"] == json!(true)))
        })
        .collect();
    let listed: HashSet<&str> = list(sp, "projects")
        .iter()
        .filter_map(|p| p["key"].as_str())
        .collect();
    let was: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("sprun:").map(str::to_string))
        .collect();
    for key in was {
        if running.get(&key) == Some(&false) {
            continue;
        }
        state.done.remove(&format!("sprun:{key}"));
        if !running.contains_key(&key) && !listed.contains(key.as_str()) {
            state.done.insert(format!("spdone:{key}"), now);
        }
    }
    for (key, stopping) in running {
        if !stopping {
            state.done.entry(format!("sprun:{key}")).or_insert(now);
        }
    }
}

/// The project keys the facility's own window offers now (hoi4_special_projects_panel with
/// facility_id: `available_now`); None when the window could not be read.
/// The visible project pool's keys as one number (LEARN-1: a refused project waits for it to
/// change). Pure.
pub(crate) fn sp_pool_signature(sp: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut keys: Vec<&str> = list(sp, "projects")
        .iter()
        .map(|p| text(&p["key"]))
        .filter(|k| !k.is_empty())
        .collect();
    keys.sort_unstable();
    keys.dedup();
    // S1936 (11 Dec 2026): a project the facility's window did not offer for want of points was
    // held while the pool's keys read the same, and the land facility stood idle from 1936.12.22
    // to 1937.02 with the point earned: the points held are part of what the refusal saw
    let mut points: Vec<(String, i64)> = list(sp, "specializations")
        .iter()
        .map(|s| {
            (
                text(&s["specialization"]).to_string(),
                s["breakthrough_points"].as_i64().unwrap_or(0),
            )
        })
        .collect();
    points.sort_unstable();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    keys.hash(&mut h);
    points.hash(&mut h);
    h.finish()
}

/// The projects the special-projects step will not send again while the visible pool reads as
/// it does now (refused, or not in the facility's window, at this pool: LEARN-1).
pub(crate) fn sp_refused_now(state: &State, sp: &Value) -> HashSet<String> {
    let sig = sp_pool_signature(sp);
    state
        .sp_refused
        .iter()
        .filter(|(_, s)| **s == sig)
        .map(|(k, _)| k.clone())
        .collect()
}

pub(super) fn special_projects_offered(
    tools: &dyn Tools,
    lease: &str,
    facility: i64,
) -> Option<HashSet<String>> {
    let read = tools
        .call(
            "hoi4_special_projects_panel",
            &json!({"facility_id": facility, "lease_token": lease}),
        )
        .ok()?;
    let rows = read["projects"].as_array()?;
    Some(
        rows.iter()
            .filter(|p| p["available_now"] == json!(true))
            .map(|p| text(&p["key"]).to_string())
            .filter(|k| !k.is_empty())
            .collect(),
    )
}

/// Special projects (`special_projects`), read from hoi4_special_projects every 7 game days and
/// again on the next tick after an action, one action per tick:
///   stop           [{"id"?,"project"|"scientist"|"facility_id","when"?,"unassign"?}] first: once
///                  `when` holds, the facility running `project` (holding `scientist`, or
///                  `facility_id`) stops its project (hoi4_special_project_stop; stopped before an
///                  iteration completes, the breakthrough points come back). With `unassign` true,
///                  or for an entry that names a `scientist`, the scientist then leaves the facility
///                  once the project has finished stopping (hoi4_special_project_unassign). A
///                  project a stop entry stopped is never started again by this step, and a freed
///                  scientist never goes back into the facility it left
///   priority       ["sp_key",..] an empty facility gets an idle scientist of its specialisation
///                  (or one with a skill in it) and the first priority (else visible) project of it;
///                  a facility that holds a scientist but runs no project gets the project alone
///   basic_research (default true) a facility with no project to start still gets the idle
///                  scientist: basic research (breakthrough progress, a research bonus of its
///                  specialisation, scientist experience); false leaves it empty
///   recruit        {"max_cost":50,"when"?} or true: a facility with no scientist and no idle one
///                  that fits recruits the offered candidate with the most skill in its
///                  specialisation (hoi4_special_project_recruit) while the read's recruit price is
///                  at most `max_cost` and the political power the plan's own pending politics
///                  picks leave (`plan_manage::politics_reserve`) covers it. Without the key
///                  nobody is recruited: political power is the politics step's to spend
pub(super) fn special_projects_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["special_projects"];
    if !cfg.is_object() || state.skipped(now, "spcheck", "x") {
        return Ok(None);
    }
    state.skip(now, "spcheck", "x", 7 * DAY);
    let sp = tools.call("hoi4_special_projects", &json!({"rules": true}))?;
    sp_completions(state, &sp, now);
    let pool_sig = sp_pool_signature(&sp);
    // an action is followed by a fresh read on the next tick, not after 7 game days
    let again = |state: &mut State| {
        state.bad.remove(&skip_key("spcheck", "x"));
    };
    // 1. stop entries
    let mut stopped_projects: HashSet<String> = HashSet::new();
    for (index, entry) in list(cfg, "stop").iter().enumerate() {
        let key = item_id(entry)
            .map_or_else(|| format!("spstop:{index}"), |id| format!("spstop:id:{id}"));
        let stopped = sp_stopped(state, &key);
        if let Some(project) = entry["project"].as_str() {
            if stopped.is_some() || state.done.contains_key(&key) {
                stopped_projects.insert(project.to_string());
            }
        }
        if state.done.contains_key(&key) || state.skipped(now, "spstop", &key) {
            continue;
        }
        if stopped.is_none()
            && !entry["when"].is_null()
            && !judge(state, tools, &entry["when"], now).is_true()
        {
            continue;
        }
        let free = entry["unassign"] == json!(true) || entry["scientist"].is_string();
        let Some(facility) = sp_facility(&sp, entry, stopped) else {
            if stopped.is_some() {
                // the facility is gone: nothing left to free
                state.done.insert(key, now);
            }
            continue;
        };
        let Some(id) = facility["facility_id"].as_i64() else {
            continue;
        };
        let project = &facility["project"];
        if project.is_object() {
            if stopped.is_some() || project["stopping"] == json!(true) {
                if stopped.is_none() {
                    state.done.insert(format!("{key}:stopped:{id}"), now);
                }
                if project["stopping"] != json!(true) {
                    // another project started there since: the facility is in use again
                    state.done.insert(key, now);
                } else if !free {
                    state.done.insert(key, now);
                }
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_special_project_stop",
                json!({"facility_id": id}),
                "sp",
            )?;
            if ok {
                state.done.insert(format!("{key}:stopped:{id}"), now);
                if !free {
                    state.done.insert(key.clone(), now);
                }
                again(state);
            } else {
                state.skip(now, "spstop", &key, 7 * DAY);
            }
            let what = text(&project["key"]);
            return Ok(Some(format!(
                "special project {what} in facility {id} stopped: {ok} {why}"
            )));
        }
        if !free || facility["scientist"].is_null() {
            state.done.insert(key, now);
            continue;
        }
        let name = text(&facility["scientist"]["name"]).to_string();
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_special_project_unassign",
            json!({"facility_id": id}),
            "sp",
        )?;
        if ok {
            state.done.insert(key, now);
            state.done.insert(format!("spfree:{id}:{name}"), now);
            again(state);
        } else {
            state.skip(now, "spstop", &key, 7 * DAY);
        }
        return Ok(Some(format!(
            "scientist {name} out of facility {id}: {ok} {why}"
        )));
    }
    // 2. empty facilities: a scientist and a project, the project alone, or basic research
    let priority = strings(cfg, "priority");
    let basic = cfg["basic_research"] != json!(false);
    let running: HashSet<String> = list(&sp, "projects")
        .iter()
        .filter(|p| !p["running_in_facility_id"].is_null())
        .map(|p| text(&p["key"]).to_string())
        .collect();
    let mut unstaffed: Option<String> = None;
    // Why each facility is as it is: the special_project_available alert's reason (g17a, 17 Nov
    // 2026: open 400 days with no word on which facility was free or why).
    let mut status: Vec<String> = Vec::new();
    for facility in list(&sp, "facilities") {
        let Some(id) = facility["facility_id"].as_i64() else {
            continue;
        };
        if !facility["project"].is_null() {
            status.push(format!(
                "facility {id}: {} running",
                text(&facility["project"]["key"])
            ));
            continue;
        }
        if state.skipped(now, "spfac", &id.to_string()) {
            status.push(format!(
                "facility {id}: free, its last start was refused (tried again after 30 days)"
            ));
            continue;
        }
        let spec = text(&facility["specialization"]).to_string();
        let held = !facility["scientist"].is_null();
        let scientist = (!held)
            .then(|| {
                list(&sp, "scientists")
                    .iter()
                    .filter(|c| c["assigned_facility_id"].is_null())
                    .filter(|c| {
                        !state
                            .done
                            .contains_key(&format!("spfree:{id}:{}", text(&c["name"])))
                    })
                    .find(|c| {
                        text(&c["specialization"]) == spec
                            || c["skills"][&spec].as_i64().unwrap_or(0) > 0
                    })
                    .map(|c| text(&c["name"]).to_string())
            })
            .flatten();
        if !held && scientist.is_none() {
            status.push(format!(
                "facility {id} ({spec}): free, no idle scientist has a {spec} skill"
            ));
            unstaffed.get_or_insert(spec);
            continue;
        }
        let pool: Vec<String> = list(&sp, "projects")
            .iter()
            .filter(|p| text(&p["specialization"]) == spec && p["running_in_facility_id"].is_null())
            .map(|p| text(&p["key"]).to_string())
            .filter(|k| !running.contains(k) && !stopped_projects.contains(k))
            // a project the breakthrough points cannot pay is not sent (the game disables its
            // Start: w163b, 29 Nov 2026, 6 refusals project_not_startable in one leg)
            .filter(|k| {
                list(&sp, "projects")
                    .iter()
                    .find(|p| text(&p["key"]) == k.as_str())
                    .is_none_or(|p| plan_omissions::project_affordable(&sp, p) != Some(false))
            })
            // a project the game refused (done already, short of points, a missing tech) or did
            // not offer in the facility's window is not picked again while the pool reads as it
            // did then (LEARN-1; film179: the engineering vehicles, finished in 1936, re-sent 7
            // times a month or two apart on the old 30/60-day rests)
            .filter(|k| state.sp_refused.get(k) != Some(&pool_sig))
            .collect();
        let project = priority
            .iter()
            .find(|k| pool.contains(k))
            .cloned()
            .or_else(|| pool.first().cloned());
        let mut args = json!({"facility_id": id});
        let what = match (&scientist, &project) {
            (_, None) if held || !basic => {
                let waits: Vec<String> = plan_omissions::facilities_waiting_for_points(&sp)
                    .into_iter()
                    .filter(|w| w.starts_with(&format!("facility {id} ")))
                    .collect();
                status.push(if let Some(w) = waits.first() {
                    w.clone()
                } else if held {
                    // the game counts a scientist in a facility with no project as basic
                    // research (breakthrough progress and a research bonus of the
                    // specialisation, scientist experience: PROGRAM_BASIC_RESEARCH,
                    // SCIENTIST_BASIC_RESEARCH_DAILY_XP_GAIN)
                    format!(
                        "facility {id} ({spec}): its scientist does basic research, no {spec} project is open \
                         (none offered or every one runs, was stopped by the plan or was refused)"
                    )
                } else {
                    format!(
                        "facility {id} ({spec}): no {spec} project is open and basic_research is off"
                    )
                });
                continue;
            }
            (Some(name), None) => {
                args["scientist"] = json!(name);
                format!("basic research in facility {id} by {name}")
            }
            (None, Some(project)) => {
                args["project"] = json!(project);
                format!("special project {project} in facility {id}")
            }
            (Some(name), Some(project)) => {
                args["scientist"] = json!(name);
                args["project"] = json!(project);
                format!("special project {project} in facility {id} by {name}")
            }
            (None, None) => continue,
        };
        let (ok, why) = state.act(tools, lease, "hoi4_special_project_assign", args, "sj")?;
        if ok {
            again(state);
        } else if let Some(project) = &project {
            // the refusal changes the next pick (p141b, 29 Nov 2026: sp_air_radar, completed in
            // the 1939 start, was sent 5 times and the engineering vehicles 3 times, the facility
            // idle 30 days between): this project rests, and the facility's own window says
            // which projects the game offers now; the next tick picks among those
            state.sp_refused.insert(project.clone(), pool_sig);
            let offered = special_projects_offered(tools, lease, id);
            match offered {
                Some(on) if !on.is_empty() => {
                    for k in &pool {
                        if !on.contains(k) {
                            state.sp_refused.insert(k.clone(), pool_sig);
                        }
                    }
                    // the facility stays free: the next tick picks among the offered ones
                    again(state);
                }
                _ => state.skip(now, "spfac", &id.to_string(), 30 * DAY),
            }
        } else {
            state.skip(now, "spfac", &id.to_string(), 30 * DAY);
        }
        return Ok(Some(format!("{what}: {ok} {why}")));
    }
    // Open projects of a specialization the country has no facility for keep the game's
    // special_project_available alert open while every facility runs (g17b, 17 Nov 2026: one
    // land facility running, the alert open 338 days): the reason names them.
    let built: HashSet<String> = list(&sp, "facilities")
        .iter()
        .map(|f| text(&f["specialization"]).to_string())
        .collect();
    let mut homeless: BTreeMap<String, usize> = BTreeMap::new();
    for p in list(&sp, "projects") {
        let spec = text(&p["specialization"]);
        if p["running_in_facility_id"].is_null() && !spec.is_empty() && !built.contains(spec) {
            *homeless.entry(spec.to_string()).or_default() += 1;
        }
    }
    if !homeless.is_empty() {
        status.push(format!(
            "open projects with no facility of their kind: {} (a facility is a building the \
             construction plan adds in a state)",
            homeless
                .iter()
                .map(|(k, n)| format!("{k} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // 3. a facility nobody can staff: recruit, within the plan's price cap and its PP reserve
    let recruit = &cfg["recruit"];
    let wanted =
        recruit.is_object() && recruit["enabled"] != json!(false) || *recruit == json!(true);
    let summary = |status: &[String], tail: &str| {
        let mut line = if status.is_empty() {
            "no facility read".to_string()
        } else {
            status.join("; ")
        };
        if !tail.is_empty() {
            line.push_str("; ");
            line.push_str(tail);
        }
        line
    };
    let short_of_staff = unstaffed.is_some();
    let Some(spec) = unstaffed.filter(|_| wanted) else {
        let tail = if short_of_staff {
            "no recruit: the plan has no special_projects.recruit"
        } else {
            ""
        };
        plan_manage::note(state, "special_projects", summary(&status, tail));
        return Ok(None);
    };
    if state.skipped(now, "sprecruit", "x") {
        let line = summary(&status, "recruit refused lately, tried again after 30 days");
        plan_manage::note(state, "special_projects", line);
        return Ok(None);
    }
    if !recruit["when"].is_null() && !judge(state, tools, &recruit["when"], now).is_true() {
        let line = summary(
            &status,
            &format!("recruit waits for its when: {}", recruit["when"]),
        );
        plan_manage::note(state, "special_projects", line);
        return Ok(None);
    }
    let Some(cost) = sp["recruitable"]["cost_political_power"].as_f64() else {
        let line = summary(
            &status,
            "recruit price unread (hoi4_special_projects recruitable)",
        );
        plan_manage::note(state, "special_projects", line);
        return Ok(None);
    };
    let max_cost = recruit["max_cost"].as_f64().unwrap_or(50.0);
    let (reserve, _) = plan_manage::politics_reserve(state, tools, plan, now);
    let pp = plan_manage::political_power(tools);
    let candidate = list(&sp["recruitable"], "candidates")
        .iter()
        .filter(|c| {
            c["skills"][&spec].as_i64().unwrap_or(0) > 0 || text(&c["specialization"]) == spec
        })
        .max_by_key(|c| c["skills"][&spec].as_i64().unwrap_or(0))
        .map(|c| text(&c["name"]).to_string());
    let why_not = if cost > max_cost {
        Some(format!("recruit price {cost} PP above max_cost {max_cost}"))
    } else if pp.is_none_or(|pp| pp - reserve < cost) {
        Some(format!(
            "political power {} less the plan's pending picks {reserve} does not cover {cost}",
            pp.map_or_else(|| "unknown".to_string(), |p| p.round().to_string())
        ))
    } else if candidate.is_none() {
        Some(format!("no offered candidate has a {spec} skill"))
    } else {
        None
    };
    if let Some(why) = why_not {
        let line = summary(
            &status,
            &format!("recruit for a {spec} facility waits: {why}"),
        );
        plan_manage::note(state, "special_projects", line);
        return Ok(None);
    }
    let name = candidate.unwrap_or_default();
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_special_project_recruit",
        json!({"scientist": name}),
        "sr",
    )?;
    if ok {
        again(state);
    } else {
        state.skip(now, "sprecruit", "x", 30 * DAY);
    }
    Ok(Some(format!(
        "recruit scientist {name} for a {spec} facility ({cost} PP): {ok} {why}"
    )))
}
