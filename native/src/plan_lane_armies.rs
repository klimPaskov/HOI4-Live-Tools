//! The armies lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// The armies standing in state `id` ("name n") when every one of them holds `max` divisions or
/// more (hoi4_army_assign then refuses army_full); None when one has room or none stands there.
pub(super) fn assign_target_full(roster: &Value, id: i64, max: u64) -> Option<String> {
    let key = id.to_string();
    let here: Vec<(&str, u64)> = list(roster, "armies")
        .iter()
        .filter(|a| a["states"][&key].as_u64().unwrap_or(0) > 0)
        .map(|a| (text(&a["army"]), a["division_count"].as_u64().unwrap_or(0)))
        .collect();
    (!here.is_empty() && here.iter().all(|(_, n)| *n >= max)).then(|| {
        here.iter()
            .map(|(a, n)| format!("{a} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// The army a gather of `pool` loose divisions goes into, with room for all of them (`max`):
/// the formation (army_layout entry bound to an army) whose state, axis, covers or guard posts
/// hold most of the loose divisions, then the plan's `armies.gather_into` (a layout name_hint or
/// an army name), then the fullest other formation, then the fullest army without battle-plan
/// orders; None (a new army) only when none has room. g17b (17 Nov 2026): fresh divisions in
/// Pomerania went into the western formations and, once those were full, into Army 1, a group
/// the overdrawn rule had made, while Armee Nord, whose region Pomerania is, held two divisions.
pub(super) fn gather_target(
    state: &State,
    plan: &Value,
    roster: &Value,
    pool: u64,
    max: u64,
) -> Option<String> {
    let rows = list(roster, "armies");
    let size = |name: &str| {
        rows.iter()
            .find(|a| text(&a["army"]) == name)
            .map(|a| a["division_count"].as_u64().unwrap_or(0))
    };
    // an army an operation owns takes no gather (the operation's guard refuses it: it27a, 18 Nov
    // 2026, 8 divisions stood outside any army for the whole Ethiopian war): a new army forms
    let room = |name: &str| {
        !state.op_owned.contains_key(name) && size(name).is_some_and(|n| n + pool <= max)
    };
    // formations in plan order: (army, states of its region)
    let formations: Vec<(String, HashSet<i64>)> = list(plan, "army_layout")
        .iter()
        .filter_map(|e| {
            let army = state.layout.get(text(&e["name_hint"]))?;
            let mut region: HashSet<i64> = e["state"].as_i64().into_iter().collect();
            for key in ["axis", "covers", "guard_states_in_order"] {
                region.extend(ints(&e[key]));
            }
            (!army.is_empty() && size(army).is_some()).then(|| (army.clone(), region))
        })
        .collect();
    let loose: Vec<(i64, u64)> = list(roster, "unassigned_by_state")
        .iter()
        .filter_map(|e| {
            Some((
                e["state_id"].as_i64()?,
                e["divisions"].as_u64().unwrap_or(1),
            ))
        })
        .collect();
    let regional = formations
        .iter()
        .filter(|(a, _)| room(a))
        .map(|(a, region)| {
            let here: u64 = loose
                .iter()
                .filter(|(s, _)| region.contains(s))
                .map(|(_, n)| n)
                .sum();
            (a, here)
        })
        .filter(|(_, here)| *here > 0)
        // most of the loose divisions; the first in plan order on a tie
        .fold(None::<(&String, u64)>, |best, (a, n)| match best {
            Some((_, m)) if m >= n => best,
            _ => Some((a, n)),
        })
        .map(|(a, _)| a.clone());
    let wanted = text(&plan["armies"]["gather_into"]).to_string();
    let wanted = state.layout.get(&wanted).cloned().unwrap_or(wanted);
    regional
        .or_else(|| (!wanted.is_empty() && room(&wanted)).then_some(wanted))
        .or_else(|| {
            formations
                .iter()
                .filter(|(a, _)| room(a))
                .max_by_key(|(a, _)| size(a))
                .map(|(a, _)| a.clone())
        })
        .or_else(|| {
            rows.iter()
                .filter(|a| a["battle_plan_orders"].as_u64().unwrap_or(0) == 0)
                .map(|a| text(&a["army"]))
                .filter(|a| room(a))
                .max_by_key(|a| size(a))
                .map(str::to_string)
        })
}

/// Why a loose stack (an hoi4_armies `unassigned_by_state` entry) cannot be assigned: it shares
/// its province with more than one army, or with one already at `max`; None when it can.
pub(super) fn shared_stack(entry: &Value, roster: &Value, max: u64) -> Option<String> {
    let shared: Vec<&String> = entry["shared_with"]
        .as_object()
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    let full = |name: &str| {
        list(roster, "armies")
            .iter()
            .find(|a| text(&a["army"]) == name)
            .and_then(|a| a["division_count"].as_u64())
            .is_some_and(|n| n >= max)
    };
    let names = || {
        shared
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if shared.len() > 1 {
        Some(format!(
            "they share a province with {} armies ({}), so no box selection takes them alone",
            shared.len(),
            names()
        ))
    } else if shared.first().is_some_and(|a| full(a)) {
        Some(format!(
            "they share a province with {}, which is full (cap {max})",
            names()
        ))
    } else {
        None
    }
}

/// Whether the armies step's gather will take the loose divisions now: the plan lets it gather
/// (`armies` set, `gather` not false) and the game shows the unassigned-divisions alert the
/// gather selects through.
pub(super) fn gather_takes_loose(tools: &dyn Tools, plan: &Value) -> bool {
    plan["armies"].is_object()
        && plan["armies"]["gather"] != json!(false)
        && tools.call("hoi4_alerts", &json!({})).is_ok_and(|read| {
            list(&read, "alerts")
                .iter()
                .any(|a| a["alert"] == json!("unassigned_divisions"))
        })
}

/// Divisions one army may hold: its commander's limit from the roster (`division_limit`: the
/// game's base plus his traits), never above the plan's `armies.max`; the plan's max may exceed
/// the commander's limit only with `armies.over_limit_reason` (an over-limit army lowers its
/// leader's bonuses; worth it only for a stated reason such as experience).
pub(super) fn command_cap(limit: &Value, plan_max: u64, cfg: &Value) -> u64 {
    let reason = cfg["over_limit_reason"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty());
    match limit.as_u64() {
        Some(l) if l > 0 && !reason => l.min(plan_max),
        _ => plan_max,
    }
}

/// Training rows with `armies` (destination armies: army names or army_layout name hints): their
/// divisions outside any army (fresh from training) join an army by command (hoi4_army_detach
/// without `army`, the in-process units family; at most 18 a call), every row in the same call,
/// so one template's trainees never wait behind another's (pr193b: one row a call, and the armour
/// row took each of the two calls the step had). The army: one the row names that has room under
/// its commander's limit (`command_cap`: the game's base plus his traits, never above the plan's
/// `armies.max`), the nearest to where the trainees stand (the fewest divisions on a tie), else
/// the nearest standing army of the same layout role with room (builder 240: an army the row
/// names may be full or not formed yet). A division put into an army takes that army's order (its
/// station's area defence, plan_operation::stations) and walks there, so the deploy province does
/// not fill (pr193b: 27 divisions in 3545 at headroom -27.9). The deploy state then decides
/// nothing about the army, so one row per template serves every army (the owner, 28 Nov 2026: one
/// training row per deploy state made ~29 lines of one template). Templates from hoi4_supply. A
/// refusal waits 7 days (`trainroute`) and the gather takes them meanwhile; an order deferred for
/// want of the input is no refusal.
pub(super) fn route_trainees(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    roster: &Value,
    max: u64,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let rows: Vec<&Value> = match &plan["training"] {
        Value::Array(a) => a.iter().collect(),
        v @ Value::Object(_) => vec![v],
        _ => return Ok(None),
    };
    let dest: Vec<(String, Vec<String>)> = rows
        .iter()
        .filter_map(|r| {
            let names: Vec<String> = list(r, "armies")
                .iter()
                .filter_map(Value::as_str)
                .map(|n| {
                    state
                        .layout
                        .get(n)
                        .filter(|a| !a.is_empty())
                        .cloned()
                        .unwrap_or_else(|| n.to_string())
                })
                .collect();
            (!names.is_empty()).then(|| (text(&r["template"]).to_string(), names))
        })
        .collect();
    let loose: Vec<String> = list(roster, "unassigned")
        .iter()
        .filter_map(|d| d.as_str().map(str::to_string))
        .collect();
    if dest.is_empty() || loose.is_empty() || state.skipped(now, "trainroute", "all") {
        return Ok(None);
    }
    let supply = tools.call("hoi4_supply", &json!({}))?;
    let mut template_of: HashMap<String, String> = HashMap::new();
    let mut state_of: HashMap<String, i64> = HashMap::new();
    let mut need_of: HashMap<String, f64> = HashMap::new();
    for d in list(&supply, "divisions") {
        let Some(id) = d["id"].as_str() else { continue };
        template_of.insert(id.to_string(), text(&d["template"]).to_string());
        if let Some(s) = d["state_id"].as_i64() {
            state_of.insert(id.to_string(), s);
        }
        if let Some(n) = d["supply_need"].as_f64() {
            need_of.insert(id.to_string(), n);
        }
    }
    // builder 275: the supply headroom of each army's station (`station_feed`), lowered as
    // trainees are sent this call; an army whose station cannot feed them is chosen last
    let fed = plan_operation::settled_supply(state, &supply);
    let mut feed = station_feed(&supply, fed);
    let cfg = &plan["armies"];
    // room under each standing army's commander limit; lowered as trainees are sent this call
    let mut room: HashMap<String, (u64, Option<i64>)> = list(roster, "armies")
        .iter()
        .filter(|a| !state.op_owned.contains_key(text(&a["army"])))
        .filter_map(|a| {
            let name = text(&a["army"]);
            let n = a["division_count"].as_u64().unwrap_or(0);
            let cap = command_cap(&a["division_limit"], max, cfg);
            (!name.is_empty()).then(|| {
                (
                    name.to_string(),
                    (cap.saturating_sub(n), a["main_state"].as_i64()),
                )
            })
        })
        .collect();
    let size = |army: &str| {
        list(roster, "armies")
            .iter()
            .find(|a| text(&a["army"]) == army)
            .and_then(|a| a["division_count"].as_u64())
            .unwrap_or(0)
    };
    // the layout role of each standing army and named army (army_layout `role` of the hint that
    // names it)
    let role: HashMap<String, String> = list(plan, "army_layout")
        .iter()
        .filter_map(|e| {
            let hint = text(&e["name_hint"]);
            let r = text(&e["role"]);
            if hint.is_empty() || r.is_empty() {
                return None;
            }
            let army = state
                .layout
                .get(hint)
                .filter(|a| !a.is_empty())
                .cloned()
                .unwrap_or_else(|| hint.to_string());
            Some((army, r.to_string()))
        })
        .collect();
    let mut lines: Vec<String> = Vec::new();
    let mut refused = false;
    let mut taken: HashSet<String> = HashSet::new();
    for (template, armies) in &dest {
        loop {
            let ids: Vec<String> = loose
                .iter()
                .filter(|d| !taken.contains(*d))
                .filter(|d| template_of.get(*d).is_some_and(|t| t == template))
                .cloned()
                .collect();
            let Some(first) = ids.first() else { break };
            let here = state_of.get(first).copied();
            // the supply the next batch draws (its first division's need for one)
            let draw = need_of.get(first).copied().unwrap_or(0.0);
            let fed = |a: &str| feed.get(a).is_none_or(|h| *h >= draw);
            let nearest = |names: &mut dyn Iterator<Item = &String>,
                           only_fed: bool|
             -> Option<(String, u64)> {
                names
                    .filter_map(|a| room.get(a).map(|(r, s)| (a, *r, *s)))
                    .filter(|(a, r, _)| *r > 0 && (!only_fed || fed(a)))
                    .min_by(|x, y| {
                        let dx = plan_military::state_distance(state, here, x.2);
                        let dy = plan_military::state_distance(state, here, y.2);
                        dx.total_cmp(&dy)
                            .then(size(x.0).cmp(&size(y.0)))
                            .then(x.0.cmp(y.0))
                    })
                    .map(|(a, r, _)| (a.clone(), r))
            };
            let roles: HashSet<&String> = armies.iter().filter_map(|a| role.get(a)).collect();
            let kin: Vec<String> = room
                .keys()
                .filter(|a| role.get(*a).is_some_and(|r| roles.contains(r)))
                .cloned()
                .collect();
            // where they can be fed first (a named army, else one of the role), then by role and
            // distance alone (the station step widens a short station)
            let named_fed = nearest(&mut armies.iter(), true);
            let kin_fed = named_fed
                .is_none()
                .then(|| nearest(&mut kin.iter(), true))
                .flatten();
            let named = named_fed.clone().or_else(|| {
                kin_fed
                    .is_none()
                    .then(|| nearest(&mut armies.iter(), false))
                    .flatten()
            });
            let target = named
                .clone()
                .or(kin_fed.clone())
                .or_else(|| nearest(&mut kin.iter(), false));
            let Some((army, free)) = target else {
                plan_manage::note(
                    state,
                    "armies",
                    format!(
                        "{} new {template} division(s): no listed army and no army of its role stands with room ({}); the gather takes them",
                        ids.len(),
                        armies.join(", ")
                    ),
                );
                break;
            };
            let ids: Vec<String> = ids.into_iter().take((free as usize).min(18)).collect();
            taken.extend(ids.iter().cloned());
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_detach",
                json!({"divisions": ids, "into": army}),
                "tr",
            )?;
            let how = if named_fed.is_some() {
                String::new()
            } else if kin_fed.is_some() {
                " (no army the row names can feed them: the nearest of its role whose station has supply headroom)".to_string()
            } else if named.is_some() {
                " (no station of the row or its role has supply headroom: the nearest the row names)".to_string()
            } else {
                " (no army the row names has room: the nearest of its role)".to_string()
            };
            lines.push(format!(
                "trainees {} {template} -> {army}{how}: {ok} {why}",
                ids.len()
            ));
            if ok {
                if let Some(e) = room.get_mut(&army) {
                    e.0 = e.0.saturating_sub(ids.len() as u64);
                }
                let drawn: f64 = ids.iter().filter_map(|d| need_of.get(d)).sum();
                if let Some(h) = feed.get_mut(&army) {
                    *h -= drawn;
                } else {
                    feed.insert(army.clone(), -drawn);
                }
                continue;
            }
            if !why.starts_with("deferred: ") {
                refused = true;
                plan_manage::note(
                    state,
                    "armies",
                    format!(
                        "new {template} divisions to {army} refused, the gather takes them: {why}"
                    ),
                );
            }
            break;
        }
        if refused {
            break;
        }
    }
    if refused {
        state.skip(now, "trainroute", "all", 7 * DAY);
    }
    if lines.is_empty() {
        return Ok(None);
    }
    Ok(Some(lines.join("; ")))
}

/// NEW DIVISIONS JOIN AN ARMY IN THE TICK THEY ARE SEEN (builder 281): once a game day, in any
/// tick, a division outside any army (hoi4_armies `unassigned`) takes the armies step at once
/// (`armies_step`: the training rows' routing, else the gather or the state-by-state assign),
/// ahead of the lanes and the war's turn. The armies step was reached only inside the war-first
/// block, 13th of its 14 steps behind a 30-second budget: pr7a (1936.10.29-1937.01.02) 3 new
/// Infanterie-Division stood in province 3545 for 64 days while Armee Mitte, the row's army, had
/// 13 places free: no tick from 10.29 to 11.28, two war turns in 64 days, and the 12.04 turn
/// (35 s: a rename acted, then the reads ran out its budget) broke before the armies step; 7
/// more stood there in 1937.01. The station choice may fall back (route_trainees); the
/// assignment does not wait for a war turn.
pub(super) fn loose_first(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !plan["armies"].is_object() || state.skipped(now, "loosefirst", "x") {
        return Ok(None);
    }
    state.skip(now, "loosefirst", "x", DAY);
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        return Ok(None);
    };
    if list(&roster, "unassigned").is_empty() {
        return Ok(None);
    }
    armies_step(state, tools, plan, lease, now)
}

/// The supply headroom of each army's station from a hoi4_supply read (builder 275): the summed
/// headroom of the provinces its divisions stand in (each province once), so a station whose
/// provinces are overdrawn reads negative; an army with no division read is absent (nothing of it
/// draws yet). A read without supply figures gives nothing. Pure.
pub(super) fn station_feed(
    supply: &Value,
    provinces: Option<plan_operation::ProvinceSupply>,
) -> HashMap<String, f64> {
    let Some(provinces) = provinces else {
        return HashMap::new();
    };
    let mut seen: HashMap<String, HashSet<i64>> = HashMap::new();
    for d in list(supply, "divisions") {
        let (army, Some(p)) = (text(&d["army"]), d["province_id"].as_i64()) else {
            continue;
        };
        if !army.is_empty() && provinces.contains_key(&p) {
            seen.entry(army.to_string()).or_default().insert(p);
        }
    }
    seen.into_iter()
        .map(|(a, ps)| (a, ps.iter().map(|p| provinces[p].1).sum()))
        .collect()
}

/// 9. every division in an army of sensible size, generals only for real armies. At war it runs
///    right after the war step: the war cannot start before its armies exist (w15: the opening's
///    armies came a month late behind research, production and construction ticks).
pub(super) fn armies_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if plan["armies"].is_object() {
        let cfg = &plan["armies"];
        let max = cfg["max"].as_u64().unwrap_or(24);
        // armies below a formation's size are folded into others (plan_formations.rs gives
        // every army its general; `min_for_general` no longer leaves small ones without)
        let min_general = cfg["min_divisions"].as_u64().unwrap_or(3);
        let mut roster = tools.call("hoi4_armies", &json!({}))?;
        // builder 231 (live d231a, 1936.06.04-15): armies an operation or a volunteer force owns are
        // not this step's to split, fill or fold (two one-division legions looked like merge
        // candidates and were asked and refused daily): they are left out, not refused
        plan_operation::hide_owned(state, &mut roster);
        // "states": [ids] limits army creation to those states, in that order (the theatre
        // first), so home garrisons do not cost the war its ticks.
        let only: Vec<i64> = list(cfg, "states")
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        // Every division outside an army goes into one army in one action, wherever it stands
        // (hoi4_army_gather: the alert's select-all, then the army card), never state by state:
        // a large country is not walked. The target is a formation with room (see
        // `gather_target`), else a new army (the split rule below restores the cap).
        // fresh divisions of a training row with `armies` go to their army by command first
        if let Some(line) = route_trainees(state, tools, plan, &roster, max, lease, now)? {
            return Ok(Some(line));
        }
        let pool = list(&roster, "unassigned").len() as u64;
        if pool == 0 {
            state.done.remove("gatherwait");
        }
        // hoi4_army_gather selects through the game's unassigned-divisions alert, which the game
        // raises some days after a division deploys: before it shows, the gather is refused
        // (g17a, 17 Nov 2026: 12 of 13 refusals, "alert is not shown") and a fresh division
        // shares a province with the army stack it deployed onto, so the state-by-state assign
        // was refused too. Fresh divisions wait for the alert, a week at most.
        let gathering = pool > 0 && cfg["gather"] != json!(false);
        let alert_shown = gathering
            && tools.call("hoi4_alerts", &json!({})).map_or(true, |read| {
                list(&read, "alerts")
                    .iter()
                    .any(|a| a["alert"] == json!("unassigned_divisions"))
            });
        let mut await_alert = false;
        if gathering && !alert_shown {
            let since = *state.done.entry("gatherwait".to_string()).or_insert(now);
            await_alert = now.saturating_sub(since) < 7 * DAY;
            if await_alert {
                plan_manage::note(
                    state,
                    "armies",
                    format!(
                        "{pool} division(s) outside an army wait for the game's unassigned-divisions \
                         alert (raised some days after they deploy), then one gather takes them \
                         all; after 7 days without it they are assigned state by state"
                    ),
                );
            }
        }
        if gathering && alert_shown && !state.skipped(now, "gather", "all") {
            let target = gather_target(state, plan, &roster, pool, max);
            let args = match &target {
                Some(t) => json!({"army": t, "max": max}),
                None => json!({"max": max}),
            };
            let (ok, why) = state.act(tools, lease, "hoi4_army_gather", args, "ga")?;
            let unavailable = !ok
                && (why.contains("capability_unavailable")
                    || why.contains("unknown_tool")
                    || why.contains("Unknown tool"));
            if !unavailable {
                state.skip(
                    now,
                    "gather",
                    "all",
                    if ok {
                        DAY
                    } else if why.contains("gui_target_unavailable") {
                        3 * DAY
                    } else {
                        7 * DAY
                    },
                );
                if !ok {
                    plan_manage::note(
                        state,
                        "armies",
                        format!(
                            "{pool} division(s) outside an army: the gather was refused ({why})"
                        ),
                    );
                }
                return Ok(Some(format!(
                    "army_gather {pool} -> {}: {ok} {why}",
                    target.as_deref().unwrap_or("new army")
                )));
            }
        }
        let mut pending: Vec<&Value> = list(&roster, "unassigned_by_state").iter().collect();
        if await_alert {
            pending.clear();
        }
        if !only.is_empty() {
            pending.retain(|e| e["state_id"].as_i64().is_some_and(|id| only.contains(&id)));
            pending.sort_by_key(|e| {
                let id = e["state_id"].as_i64().unwrap_or(0);
                only.iter().position(|o| *o == id).unwrap_or(usize::MAX)
            });
        }
        for entry in pending {
            let Some(id) = entry["state_id"].as_i64() else {
                continue;
            };
            let key = id.to_string();
            // `armyrefused` is a refusal the game repeats, kept apart from `armycreate`: the
            // unassigned-divisions alert nudges `armycreate` timers, and a 20-day rest set there
            // was cleared at once (g17b, 17 Nov 2026: three refused assigns in 11 s).
            if state.skipped(now, "armycreate", &key) || state.skipped(now, "armyrefused", &key) {
                continue;
            }
            // "absorb": true|"assign" folds unassigned divisions into the army that
            // stands there (or makes a new one when none does) without deleting it;
            // "assign" never falls back to the merging absorb_existing path.
            let assign = cfg["absorb"] == json!(true) || cfg["absorb"] == json!("assign");
            // hoi4_army_assign joins the divisions to an army standing in the state and refuses
            // when every such army is at the cap (g17a: army_full for Armee Mitte and Armee Süd
            // at 24); those divisions are the gather's (any army with room).
            if assign {
                if let Some(full) = assign_target_full(&roster, id, max) {
                    state.skip(now, "armycreate", &key, 7 * DAY);
                    plan_manage::note(
                        state,
                        "armies",
                        format!(
                            "state {id}: no assign, every army standing there is full ({full}, \
                             cap {max}); its divisions wait for the gather"
                        ),
                    );
                    continue;
                }
            }
            // A loose stack sharing its province with more than one army, or with a full one,
            // cannot be box-selected into any army: hoi4_army_assign refuses it every time (g17b,
            // 17 Nov 2026: selection_unavailable four times for divisions of state 63 standing
            // with Armee West Nord and Army 1). Nothing is sent; the gather takes them.
            if assign {
                if let Some(why) = shared_stack(entry, &roster, max) {
                    state.skip(now, "armyrefused", &key, 20 * DAY);
                    let ids = strings(entry, "division_ids").join(", ");
                    plan_manage::note(
                        state,
                        "armies",
                        format!("state {id}: no assign for {ids}: {why}; the gather takes them"),
                    );
                    continue;
                }
            }
            let assigned = if assign {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_assign",
                    json!({"state_id": id}),
                    "as",
                )?;
                // an unmapped control or an older backend: try the older paths
                let unavailable = !ok
                    && cfg["absorb"] == json!(true)
                    && (why.contains("capability_unavailable") || why.contains("unknown"));
                (!unavailable).then_some((ok, why))
            } else {
                None
            };
            if let Some((ok, why)) = assigned {
                state.skip(now, "armycreate", &key, if ok { DAY } else { 2 * DAY });
                if why.contains("selection_mismatch") || why.contains("selection_unavailable") {
                    // the division shares its province with another army's stack: no click
                    // takes it alone, so the gather owns it (g17a: three refusals in 11 s)
                    state.skip(now, "armyrefused", &key, 20 * DAY);
                }
                if !ok {
                    plan_manage::note(
                        state,
                        "armies",
                        format!(
                            "state {id}: assign refused, the gather takes its divisions: {why}"
                        ),
                    );
                }
                return Ok(Some(format!("army_assign state {id}: {ok} {why}")));
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_create",
                json!({"state_id": id}),
                "ac",
            )?;
            let (ok, why) = if !ok
                && why.contains("Divisions of an existing")
                && cfg["absorb"] == json!(true)
            {
                state.act(
                    tools,
                    lease,
                    "hoi4_army_create",
                    json!({"state_id": id, "absorb_existing": true}),
                    "ab",
                )?
            } else {
                (ok, why)
            };
            // Whether or not it worked, give the game time before trying the
            // same state again (a box selection can miss stacked divisions).
            state.skip(
                now,
                "armycreate",
                &key,
                if ok {
                    DAY
                } else if why.contains("selection_mismatch") {
                    20 * DAY
                } else {
                    // a box that selects nothing does not fix itself in two days (live
                    // 6 Nov 2026: Somaliland retried every tick and starved the war stage)
                    10 * DAY
                },
            );
            return Ok(Some(format!("army_create state {id}: {ok} {why}")));
        }
        for army in list(&roster, "armies") {
            let name = text(&army["army"]);
            let count = army["division_count"].as_u64().unwrap_or(0);
            // the commander's own limit (the game's base plus his traits) unless the plan allows
            // more with a reason (`armies.over_limit_reason`, e.g. experience for one general)
            let cap = command_cap(&army["division_limit"], max, cfg);
            if count > cap && !state.skipped(now, "armysplit", name) {
                let chunk = (count - cap).clamp(1, 19);
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_split",
                    json!({"army": name, "count": chunk, "over_limit": true}),
                    "sp",
                )?;
                if !ok {
                    state.skip(now, "armysplit", name, 2 * DAY);
                }
                return Ok(Some(format!("army_split {name} {chunk}: {ok} {why}")));
            }
        }
        // Consolidate: fold the smallest army below `min_for_general` into the army that ends
        // fullest without passing `max` (hoi4_army_merge), so generals lead real armies. Armies
        // with a planned role (layout, guard, hold) are left out on both sides.
        // An army with battle-plan orders is never emptied (the game deletes its orders).
        if cfg["consolidate"] != json!(false) {
            // Armies with a planned role (army_layout, a guard post or a hold_targets post) are
            // small on purpose: never fold them into others or others into them. Nor is an army
            // the executor formed for a purpose that still holds (war_cool: a landing army).
            let roles: HashSet<String> = state
                .layout
                .values()
                .filter(|a| !a.is_empty())
                .cloned()
                .chain(state.war_guard.keys().cloned())
                .chain(
                    state
                        .war_cool
                        .iter()
                        .filter(|(_, until)| **until > now)
                        .map(|(a, _)| a.clone()),
                )
                .collect();
            // Armies holding divisions a sea-transfer route detached or sent to sea are on
            // their way out (plan_ship.rs): folding them back starts a loop.
            let sailing = plan_ship::claimed(state);
            let mut sizes: Vec<(String, u64, bool)> = list(&roster, "armies")
                .iter()
                .filter(|a| !roles.contains(text(&a["army"])))
                .filter(|a| {
                    !list(a, "divisions")
                        .iter()
                        .any(|d| d.as_str().is_some_and(|id| sailing.contains(id)))
                })
                .map(|a| {
                    (
                        text(&a["army"]).to_string(),
                        a["division_count"].as_u64().unwrap_or(0),
                        a["battle_plan_orders"].as_u64().unwrap_or(0) > 0,
                    )
                })
                .filter(|(_, n, _)| *n > 0)
                .collect();
            sizes.sort_by_key(|(_, n, _)| *n);
            let source = sizes
                .iter()
                .find(|(name, n, orders)| {
                    *n < min_general && !orders && !state.skipped(now, "armymerge", name)
                })
                .cloned();
            if let Some((source, n, _)) = source {
                let target = sizes
                    .iter()
                    .filter(|(name, m, _)| *name != source && n + m <= max)
                    .max_by_key(|(_, m, _)| *m)
                    .cloned();
                if let Some((target, _, _)) = target {
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_army_merge",
                        json!({"source": source, "target": target}),
                        "mg",
                    )?;
                    if !ok {
                        state.skip(now, "armymerge", &source, 2 * DAY);
                    }
                    return Ok(Some(format!("army_merge {source} -> {target}: {ok} {why}")));
                }
            }
        }
        // Generals are given by plan_formations.rs (command_step), for every army.
    }
    Ok(None)
}

