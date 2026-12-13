//! The production lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// Production lines (tick step 7) added once. The done-memory is kept in plan_state.json, and a line
/// that already exists in the game counts as done too (a restart on 1 Nov 2026, before the
/// memory was persisted, re-added five lines).
pub(super) fn production_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let mut existing: Option<HashSet<String>> = None;
    // 7-. `remove: true` entries: the executor removes every own line of that equipment
    // (hoi4_production_set factories 0 presses the line's close button), addressed by the live
    // entry_index, so the player never has to look up line numbers.
    let removals: Vec<String> = list(plan, "production")
        .iter()
        .filter(|l| {
            l["remove"] == json!(true) && reached(l, now) && !removal_superseded(plan, l, now)
        })
        .map(|l| text(&l["equipment"]).to_string())
        .filter(|e| {
            !e.is_empty()
                && !state.done.contains_key(&format!("prodrm:{e}"))
                && !state.skipped(now, "prodrm", e)
        })
        .collect();
    if !removals.is_empty() {
        let Ok(rows) = plan_manage::all_lines(tools) else {
            // never act on a line list that was not read
            for equipment in &removals {
                state.skip(now, "prodrm", equipment, DAY);
            }
            return Ok(None);
        };
        for equipment in &removals {
            let live = rows
                .iter()
                .find(|l| text(&l["equipment_id"]) == equipment.as_str())
                .cloned();
            let Some(live) = live else {
                state.done.insert(format!("prodrm:{equipment}"), now);
                continue;
            };
            // A naval line holds a ship in progress: deleting it throws the hull away (PR06). The
            // line's progress is read (hoi4_production_lines output.progress): past half built,
            // the ship is finished first and the line removed after it; unread progress waits
            // for an explicit `from` date (the strategist's estimate). pr2 kept two `remove`
            // hull lines all run because no `from` was given.
            let entry = list(plan, "production")
                .iter()
                .find(|l| text(&l["equipment"]) == equipment.as_str() && l["remove"] == json!(true))
                .cloned()
                .unwrap_or_default();
            if text(&live["line_kind"]) == "naval" {
                let progress = live["output"]["progress"].as_f64();
                let wait = match progress {
                    Some(p) => p >= 0.5,
                    None => entry["from"].is_null(),
                };
                if wait {
                    state.skip(now, "prodrm", equipment, 14 * DAY);
                    continue;
                }
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_production_set",
                json!({"line": live["entry_index"], "equipment": equipment, "factories": 0}),
                "prm",
            )?;
            if !ok {
                state.skip(now, "prodrm", equipment, 3 * DAY);
            }
            return Ok(Some(format!(
                "production remove {equipment} (line {}): {ok} {why}",
                live["entry_index"]
            )));
        }
    }
    for line in list(plan, "production") {
        // a `replace` entry changes a live line (plan_affairs.rs line switches); it adds none
        if line["remove"] == json!(true) || !line["replace"].is_null() {
            continue;
        }
        let equipment = text(&line["equipment"]).to_string();
        if state.done.contains_key(&format!("prod:{equipment}"))
            || state.skipped(now, "prod", &equipment)
            || !reached(line, now)
            // no producible design at the last add and none made since: asked again once a
            // design is made (plan_affairs.rs designs) or the hold ends
            || plan_manage::no_design(state, &equipment, now)
        {
            continue;
        }
        if existing.is_none() {
            // An unread list is no empty list: nothing is added blind (a bad page size made
            // every read fail and each plan line was added a second time, live 17 Nov 2026).
            let Ok(rows) = plan_manage::all_lines(tools) else {
                state.skip(now, "prod", &equipment, DAY);
                continue;
            };
            // naval lines are one ship each: only an exact match counts there
            existing = Some(
                rows.iter()
                    .filter_map(|l| {
                        let e = l["equipment_id"].as_str()?;
                        Some(if l["line_kind"] == json!("naval") {
                            format!("={e}")
                        } else {
                            e.to_string()
                        })
                    })
                    .collect(),
            );
        }
        // A line of the same family already runs (another variant or tier): the plan's entry
        // is that line. A tier switch is a `replace` entry (plan_affairs.rs), never a second line;
        // the balance rule sizes it.
        if existing.as_ref().is_some_and(|e| {
            e.contains(&equipment)
                || e.contains(&format!("={equipment}"))
                || e.iter().any(|have| {
                    !have.starts_with('=')
                        && plan_manage::family(have) == plan_manage::family(&equipment)
                })
        }) {
            state.done.insert(format!("prod:{equipment}"), now);
            continue;
        }
        // A row whose design is still to be made (the plan's designs item, not made yet) is held
        // without a post when the country has no own design of the equipment either: the add can
        // only be refused, and a refusal wakes the player (p10a, 1939: d_flakpz's base is not
        // made, d_flammpanzer's flamethrower needs a special project; light_tank_aa_chassis_1 and
        // medium_tank_flame_chassis_1 were posted, refused invalid_target and woke the player on
        // 09.13, 09.22 and 10.16). The factories stay with the other lines (the balance sizes
        // them); the hold ends at once when the design is made (plan_affairs.rs design_made).
        if let Some(wait) = plan_affairs::design_wait(state, plan, line) {
            match own_design_of(tools, &equipment) {
                Some(true) => {}
                found => {
                    let unread = found.is_none();
                    state.skip(now, "prod", &equipment, if unread { DAY } else { 14 * DAY });
                    let key = format!("production_wait {equipment}");
                    let why = if unread {
                        format!("{equipment} line held: waits for {wait} (own designs not read)")
                    } else {
                        format!(
                            "{equipment} line held, nothing posted: waits for {wait}; no own design \
                             of it yet, its factories stay with the other lines"
                        )
                    };
                    if plan_manage::notes(state).get(&key) != Some(&why) {
                        plan_manage::note(state, &key, why);
                    }
                    continue;
                }
            }
        }
        // A new line asks only for the factories that are free now (at least one): a request
        // above that takes every factory built later before any other line gets one.
        let free = tools
            .call("hoi4_economy", &json!({}))
            .ok()
            .and_then(|e| e["factory_trigger_count"]["military"].as_i64())
            .zip(plan_manage::all_lines(tools).ok().map(|rows| {
                rows.iter()
                    .filter(|l| l["line_kind"] == json!("military"))
                    .map(|l| {
                        l["factory_counters"]["requested_factories_raw_signed"]
                            .as_i64()
                            .unwrap_or(0)
                    })
                    .sum::<i64>()
            }))
            .map(|(total, used)| total - used);
        let want = line["factories"].as_i64().unwrap_or(5).max(1);
        let factories = free.map_or(want, |f| want.min(f.max(1)));
        let mut args = json!({"equipment": equipment, "factories": factories});
        // The organisation the line is made with (MIO traits apply to it, its funds grow from
        // it). Sent only once the tool can choose it; until then the line is added without one
        // and the receipt line says so.
        let org = line_organisation(line);
        let mut held = String::new();
        if let Some(org) = &org {
            if arg_built("hoi4_production_add", "organization") {
                args["organization"] = json!(org);
            } else {
                held = format!(
                    " (organisation {org} not set: choosing it is not built yet, gap register \
                     mio.line_manufacturer)"
                );
            }
        }
        let (mut ok, mut why) =
            state.act(tools, lease, "hoi4_production_add", args.clone(), "pr")?;
        // the named model is not offered while a newer one of its kind is (a 1939 start offers
        // the Submarine II hull and no Submarine I): the next newer offered of its kind, at once
        // (t1939k, 24 Nov 2026: the U-boat line was given up after one refusal and the dockyards
        // stood idle through the Polish war)
        if !ok && why.contains("No producible design") {
            // the refusal's list of offered models is cut short in the receipt: the offered
            // newer model named there, else the next two model numbers, one call each
            let tries: Vec<String> = untried_models(&equipment, &why);
            for newer in tries {
                args["equipment"] = json!(newer);
                let (ok2, why2) =
                    state.act(tools, lease, "hoi4_production_add", args.clone(), "pr")?;
                (ok, why) = (
                    ok2,
                    format!("{why2} ({equipment} not offered: {newer} tried)"),
                );
                if ok || !why2.contains("No producible design") {
                    break;
                }
            }
        }
        if ok {
            state.done.insert(format!("prod:{equipment}"), now);
            // the line's age for the mature-line guard (plan_affairs.rs): only lines the
            // executor added are known to be young
            state.done.insert(format!("prodadd:{equipment}"), now);
        } else {
            plan_manage::mark_no_design(state, &equipment, &why, now);
            state.skip(now, "prod", &equipment, 14 * DAY);
            // the design the row names and why it is not made yet, so the refusal names its cause
            if why.contains("No producible design") {
                if let Some(wait) = plan_affairs::design_wait(state, plan, line) {
                    held.push_str(&format!(" (waits for {wait})"));
                }
            }
        }
        return Ok(Some(format!("production {equipment}: {ok} {why}{held}")));
    }
    Ok(None)
}

/// Whether the country has an own design of `equipment` that is not decommissioned (hoi4_designs
/// `hull_or_chassis`): Some(true) the game can make a line of it, Some(false) not, None unread.
pub(super) fn own_design_of(tools: &dyn Tools, equipment: &str) -> Option<bool> {
    let read = tools.call("hoi4_designs", &json!({})).ok()?;
    let designs = read.get("designs")?.as_array()?;
    Some(
        designs
            .iter()
            .any(|d| text(&d["hull_or_chassis"]) == equipment && d["obsolete"] != json!(true)),
    )
}

/// The next newer model of `equipment`'s kind (its name without the trailing `_<n>`) that a
/// production refusal lists as offered (the nearest to what the plan asked). Pure.
pub(super) fn newer_offered(equipment: &str, why: &str) -> Option<String> {
    let (_, offered) = why.split_once("offered: ")?;
    let split = |name: &str| -> Option<(String, u32)> {
        let (base, n) = name.rsplit_once('_')?;
        Some((base.to_string(), n.parse().ok()?))
    };
    let (base, asked) = split(equipment)?;
    offered
        .split(',')
        .map(|t| t.trim().trim_end_matches(['.', ')', ';']))
        .filter_map(|t| split(t).map(|(b, n)| (b, n, t.to_string())))
        .filter(|(b, n, _)| *b == base && *n > asked)
        .min_by_key(|(_, n, _)| *n)
        .map(|(_, _, t)| t)
}

/// The models a 'No producible design' refusal leaves to try for `equipment`: the next newer
/// offered model of its kind; none when the refusal lists what is offered and no newer one of the
/// kind is among them (engineer 159: p155a sent medium_tank_flame_chassis_2 and _3 and
/// light_tank_aa_chassis_2 and _3 blind after the list had shown none of them: 4 of its 6
/// unverified production adds); the next two model numbers only when the refusal carries no list.
/// Pure.
pub(super) fn untried_models(equipment: &str, why: &str) -> Vec<String> {
    match newer_offered(equipment, why) {
        Some(newer) => vec![newer],
        None if why.contains("offered: ") => Vec::new(),
        None => successors(equipment, 2),
    }
}

/// The next `n` model names after `equipment` (`ship_hull_submarine_1` -> `_2`, `_3`). Pure.
pub(super) fn successors(equipment: &str, n: u32) -> Vec<String> {
    let Some((base, num)) = equipment.rsplit_once('_') else {
        return Vec::new();
    };
    let Ok(num) = num.parse::<u32>() else {
        return Vec::new();
    };
    (1..=n).map(|i| format!("{base}_{}", num + i)).collect()
}

/// The organisation a `production` entry names for its line (`organization`, or `organisation`).
pub(super) fn line_organisation(line: &Value) -> Option<String> {
    ["organization", "organisation"]
        .iter()
        .filter_map(|k| line[*k].as_str())
        .map(str::trim)
        .find(|o| !o.is_empty())
        .map(str::to_string)
}

