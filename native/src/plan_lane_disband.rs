//! The disband lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// `disband`: {"templates":["Camicie Nere",..],"keep_states":[ids],"max":N}: divisions of these
/// templates in an army, standing outside `keep_states` (default: war.theatre), are disbanded
/// one army at a time so their men and equipment refill the fighting armies (Ethiopia run 10:
/// disbanding home divisions took the African armies from 30% to 100% equipment). Never a
/// division the capital does not reach over own-controlled land (overseas 75% of the equipment
/// is lost; hoi4_wars capital_land, unreadable: nothing is disbanded) nor one of an army at
/// encirclement risk (plan_war.rs).
pub(super) fn disband_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["disband"];
    if cfg["consolidate"].is_object() {
        if let Some(step) = consolidate_step(state, tools, plan, lease, now)? {
            return Ok(Some(step));
        }
    }
    let templates = strings(cfg, "templates");
    if templates.is_empty() {
        return Ok(None);
    }
    let max = cfg["max"].as_u64().unwrap_or(u64::MAX);
    if state.disbanded >= max {
        plan_manage::note(
            state,
            "disband",
            format!("disband.max {max} reached ({} disbanded)", state.disbanded),
        );
        return Ok(None);
    }
    if state.skipped(now, "disband", "all") {
        return Ok(None);
    }
    let keep: HashSet<i64> = list(cfg, "keep_states")
        .iter()
        .chain(list(&plan["war"], "theatre").iter())
        .filter_map(Value::as_i64)
        .collect();
    // Only divisions standing in own states are candidates: an army fighting in enemy land
    // is never thinned (live 6 Nov 2026: Army 1 in Hararghe was picked).
    let me = text(&tools.call("hoi4_overview", &json!({}))?["player"]).to_string();
    // Own land: controlled by us and owned by us or by a country no longer at war with us (land
    // of a capitulated enemy is held, not fought over). Counting only owned states, every army
    // standing in conquered land counted as fighting for good, and the weak formations in it were
    // never disbanded (t1939n, 27 Nov 2026: weak_formation_fielded "acted 6x, no effect").
    // (an unreadable war list counts every other owner as an enemy, as before)
    let enemies: Option<Vec<String>> = tools
        .call("hoi4_wars", &json!({}))
        .ok()
        .map(|w| plan_speed::enemies_at_war(&w));
    let own: HashSet<i64> = list(&tools.call("hoi4_states", &json!({"query": me}))?, "states")
        .iter()
        .filter(|row| {
            let owner = text(&row["owner"]);
            text(&row["controller"]) == me
                && (owner == me
                    || enemies
                        .as_ref()
                        .is_some_and(|e| !e.iter().any(|t| t.as_str() == owner)))
        })
        .filter_map(|row| row["state_id"].as_i64())
        .collect();
    let Some(home) = plan_war::home_land(state, tools) else {
        state.skip(now, "disband", "all", 7 * DAY);
        plan_manage::note(
            state,
            "disband",
            "the home land is unreadable: tried again in 7 days",
        );
        return Ok(None);
    };
    let supply = tools.call("hoi4_supply", &json!({}))?;
    // Divisions a sea-transfer route still wants, and those at sea, are not disbanded.
    let (shipping, sailing) = plan_ship::reserved(state, plan, now);
    // Armies with a division in enemy-held land are fighting and left whole; a home army with
    // a few divisions already in the theatre is not. An army at encirclement risk is never
    // thinned (only 20% of the manpower would return).
    let mut fighting: HashSet<String> = plan_war::encircled(tools);
    let mut overseas: Vec<String> = Vec::new();
    for d in list(&supply, "divisions") {
        if let (Some(army), Some(at)) = (d["army"].as_str(), d["state_id"].as_i64()) {
            if !own.contains(&at) {
                fighting.insert(army.to_string());
            }
        }
    }
    let mut by_army: Vec<(String, Vec<String>)> = Vec::new();
    // why each wanted division stays (the rule's note when it disbands nothing)
    let mut stay: Vec<(String, usize)> = Vec::new();
    // Loose divisions (in no army) that the plan would disband, by the state they stand in. The
    // tool disbands divisions of an army, so they are formed into one first (below).
    let mut loose: Vec<(i64, Vec<String>)> = Vec::new();
    for d in list(&supply, "divisions") {
        if d["army"].is_null() {
            if let (Some(id), Some(at)) = (d["id"].as_str(), d["state_id"].as_i64()) {
                if templates.iter().any(|t| t == text(&d["template"]))
                    && !shipping.contains(text(&d["template"]))
                    && own.contains(&at)
                    && !keep.contains(&at)
                    && home.contains(&at)
                    && !state.skipped(now, "disband", &format!("loose:{at}"))
                {
                    match loose.iter_mut().find(|(s, _)| *s == at) {
                        Some((_, ids)) => ids.push(id.to_string()),
                        None => loose.push((at, vec![id.to_string()])),
                    }
                }
            }
        }
        let (Some(army), Some(id)) = (d["army"].as_str(), d["id"].as_str()) else {
            continue;
        };
        // Each division is judged where it stands: one division of a home army that already
        // reached the theatre no longer shields the rest (w16: Army 5 kept nine divisions in
        // Italy while the African infantry fought at 13-33% equipment).
        let standing = d["state_id"].as_i64();
        let candidate = standing.is_some_and(|at| own.contains(&at) && !keep.contains(&at));
        let wanted = templates.iter().any(|t| t == text(&d["template"]))
            && !shipping.contains(text(&d["template"]))
            && !sailing.contains(text(&d["id"]));
        if wanted && candidate && !standing.is_some_and(|at| home.contains(&at)) {
            overseas.push(id.to_string());
            continue;
        }
        if wanted {
            let why = if !candidate {
                Some(if standing.is_some_and(|at| keep.contains(&at)) {
                    "in a kept state (disband.keep_states or the war's theatre)"
                } else {
                    "on land that is not ours"
                })
            } else if fighting.contains(army) {
                Some("in an army fighting in enemy-held land or at risk of encirclement")
            } else if state.skipped(now, "disband", army) {
                Some("in an army whose disband the game refused lately")
            } else {
                None
            };
            if let Some(why) = why {
                let line = format!("{} ({army})", why);
                match stay.iter_mut().find(|(w, _)| *w == line) {
                    Some((_, n)) => *n += 1,
                    None => stay.push((line, 1)),
                }
                continue;
            }
        }
        if !wanted {
            continue;
        }
        match by_army.iter_mut().find(|(a, _)| a == army) {
            Some((_, ids)) => ids.push(id.to_string()),
            None => by_army.push((army.to_string(), vec![id.to_string()])),
        }
    }
    plan_war::overseas_note(state, &overseas);
    let Some((army, mut ids)) = by_army.into_iter().next() else {
        // No army to thin: the loose divisions of one state (the largest group first) are
        // formed into an army, which the next tick disbands. Home divisions of a country that
        // fights overseas stand in no army; left alone they keep the equipment the front lacks
        // (live 15 Nov 2026: 21 loose home divisions, front armies at 0.0-0.4 fill).
        loose.sort_by_key(|(_, ids)| std::cmp::Reverse(ids.len()));
        if let Some((at, ids)) = loose.into_iter().next() {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_assign",
                json!({"state_id": at}),
                "db",
            )?;
            if !ok {
                state.skip(now, "disband", &format!("loose:{at}"), 5 * DAY);
            }
            return Ok(Some(format!(
                "disband: {} loose division(s) in state {at} formed into an army first: {ok} {why}",
                ids.len()
            )));
        }
        state.skip(now, "disband", "all", 7 * DAY);
        let shown: Vec<String> = stay
            .iter()
            .take(6)
            .map(|(why, n)| format!("{n} {why}"))
            .collect();
        plan_manage::note(
            state,
            "disband",
            if shown.is_empty() {
                format!(
                    "no division of {} stands to disband (none fielded, all overseas or shipped)",
                    templates.join(", ")
                )
            } else {
                format!(
                    "nothing disbanded, the wanted divisions stay: {}; looked at again in 7 days",
                    shown.join("; ")
                )
            },
        );
        return Ok(None);
    };
    ids.truncate((max - state.disbanded).min(24) as usize);
    let count = ids.len();
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_division_disband",
        json!({"army": army, "divisions": ids}),
        "db",
    )?;
    if ok {
        state.disbanded += count as u64;
    } else {
        state.skip(now, "disband", &army, 3 * DAY);
    }
    Ok(Some(format!("disband {count} from {army}: {ok} {why}")))
}

/// The divisions to disband so the rest come near full: the weakest first, as few as bring the
/// mean equipment fill (their equipment returns to the pool and refills the others) to
/// `until`, never below `keep` divisions. `fills` are (id, fill) of every division counted;
/// only those `may_go` are cut (one on own land, out of a fight, the game not refusing it).
pub(crate) fn consolidation(
    fills: &[(String, f64)],
    until: f64,
    keep: usize,
    may_go: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let n = fills.len();
    if n <= keep {
        return Vec::new();
    }
    let total: f64 = fills.iter().map(|f| f.1.clamp(0.0, 1.0)).sum();
    let mut weakest: Vec<&(String, f64)> = fills.iter().filter(|f| may_go(&f.0)).collect();
    weakest.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut out = Vec::new();
    for (m, d) in weakest.into_iter().enumerate() {
        let left = n - m;
        if left <= keep || total / left as f64 >= until {
            break;
        }
        out.push(d.0.clone());
    }
    out
}

/// `disband.consolidate` {"until_fill": 0.85, "keep": 14, "when": predicate}: a country whose
/// divisions all stand short of equipment (Ethiopia 1936: rifles at zero all war, fill 0.5 and
/// less) disbands its weakest divisions on own-controlled land, as few as bring the mean fill of
/// the rest to `until_fill`, never below `keep`; the equipment of the disbanded divisions refills
/// the others. Never a division of an army in enemy-held land or at encirclement risk.
pub(super) fn consolidate_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["disband"]["consolidate"];
    if state.skipped(now, "disband", "consolidate") {
        return Ok(None);
    }
    if cfg.get("when").is_some_and(|w| !w.is_null())
        && judge(state, tools, &cfg["when"], now) != Truth::True
    {
        state.skip(now, "disband", "consolidate", DAY);
        return Ok(None);
    }
    let until = cfg["until_fill"].as_f64().unwrap_or(0.85).clamp(0.1, 1.0);
    let Some(keep) = cfg["keep"].as_u64() else {
        return Ok(None);
    };
    let me = text(&tools.call("hoi4_overview", &json!({}))?["player"]).to_string();
    let own: HashSet<i64> = list(&tools.call("hoi4_states", &json!({"query": me}))?, "states")
        .iter()
        .filter(|row| text(&row["controller"]) == me)
        .filter_map(|row| row["state_id"].as_i64())
        .collect();
    let supply = tools.call("hoi4_supply", &json!({}))?;
    let mut fighting: HashSet<String> = plan_war::encircled(tools);
    for d in list(&supply, "divisions") {
        if let (Some(army), Some(at)) = (d["army"].as_str(), d["state_id"].as_i64()) {
            if !own.contains(&at) {
                fighting.insert(army.to_string());
            }
        }
    }
    let divisions = list(&supply, "divisions");
    let present: HashSet<&str> = divisions.iter().filter_map(|d| d["id"].as_str()).collect();
    let pending: Vec<(String, GameHour)> = state.disband_pending.drain().collect();
    for (id, at) in pending {
        if !present.contains(id.as_str()) {
            state.disbanded += 1;
        } else if now >= at + DAY {
            state.undisbandable.insert(id);
        } else {
            state.disband_pending.insert(id, at);
        }
    }
    let fills: Vec<(String, f64)> = divisions
        .iter()
        .filter_map(|d| {
            Some((
                d["id"].as_str()?.to_string(),
                d["equipment_fill_min"].as_f64()?,
            ))
        })
        .collect();
    // the divisions that may go: on own land, not in a fight, not refused by the game before
    // (all of them count toward the fill and toward `keep`)
    let army_of: HashMap<String, String> = divisions
        .iter()
        .filter_map(|d| {
            let (id, army, at) = (
                d["id"].as_str()?,
                d["army"].as_str()?,
                d["state_id"].as_i64()?,
            );
            (own.contains(&at)
                && !fighting.contains(army)
                && !state.undisbandable.contains(id)
                && !state.disband_pending.contains_key(id))
            .then(|| (id.to_string(), army.to_string()))
        })
        .collect();
    let cut = consolidation(&fills, until, keep as usize, &|id| army_of.contains_key(id));
    let Some((army, ids)) = cut
        .first()
        .and_then(|id| Some((army_of.get(id)?.clone(), vec![id.clone()])))
    else {
        state.skip(now, "disband", "consolidate", 3 * DAY);
        return Ok(None);
    };
    // one division per order: a refusal then names its division (e11: the start divisions of
    // a locked template refused every press, and the run never learned which)
    let count = ids.len();
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_division_disband",
        json!({"army": army, "divisions": ids}),
        "dc",
    )?;
    if ok {
        state.disbanded += count as u64;
    } else {
        state.disband_pending.insert(ids[0].clone(), now);
    }
    // the pool refills the rest over some days before the next count
    state.skip(
        now,
        "disband",
        "consolidate",
        if ok { DAY } else { DAY / 4 },
    );
    Ok(Some(format!(
        "disband (consolidate to {until:.2} fill, keep {keep}) {count} from {army}: {ok} {why}"
    )))
}

