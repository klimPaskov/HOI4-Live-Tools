//! The air war lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// Air at war, in the war-first block right after the armies (`war_burst`): the plan's
/// `air_plan` (its superiority entries over the fighting regions, then support), then the default
/// war missions of the wings it leaves. As one domain turn among ten (`manage`, `extras`) the
/// air waited up to days behind the war and flew one wing per turn.
pub(super) fn air_war_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // In peace only for a prepared operation: its wings go to bases in range and take their
    // missions over its regions before the declaration (in peace the game takes a mission over a
    // foreign region; o1c-o1n: at war the wings first tried from inland bases out of range, were
    // rebased late, and none flew over the operation by day 14).
    if !state.war_active {
        if !plan_operation::active(state) {
            return Ok(None);
        }
        // the plan's own air entries (their `when` gates them) before the default missions: the
        // wings of a finished war rebase to the next one before its declaration (w42s1, 23 Nov
        // 2026: the air plan never ran in the prepare and 2,099 planes stood in Poland on the
        // war day in the West)
        if let Some(line) = plan_manage::air_plan_step(state, tools, plan, lease, now)? {
            return Ok(Some(line));
        }
        return air_war_missions(state, tools, plan, lease, now);
    }
    // wings to the attacking armies before the air plan and the default missions take the rest (once a game day: the
    // rule skips itself; as a plain lane it first ran on war day 14 in w69a/w69b, 24 Nov 2026, behind the other lanes)
    if let Some(line) = plan_military::air_attach_rule(state, tools, plan, lease, now)? {
        return Ok(Some(line));
    }
    if let Some(line) = plan_manage::air_plan_step(state, tools, plan, lease, now)? {
        return Ok(Some(line));
    }
    air_war_missions(state, tools, plan, lease, now)
}

/// `air.war_missions`: every standing-by wing based on a front flies its type's war mission over
/// the enemy side (one wing per call): over the target states of the own executing offensives
/// first (the operation), else over the enemy states across the border its base lies on. Never
/// over the own base state: e1c1 (18 Nov 2026) sent 1,400 fighters and the CAS over a quiet own
/// state while the battle for Poland was fought one region further.
pub(super) fn air_war_missions(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !state.skipped(now, "aircheck", "x") && default_war_missions_on(state, plan, now, tools) {
        let wars = tools.call("hoi4_wars", &json!({}))?;
        let operation = operation_targets(tools);
        let at_war = state.war_active
            || list(&wars, "borders")
                .iter()
                .any(|b| b["hostile"] == json!(true));
        if !at_war && operation.is_empty() {
            return Ok(None);
        }
        // The borders the air works from: at war the hostile ones; in peace (a prepared
        // operation) the borders facing the operation's targets.
        let borders: Vec<&Value> = list(&wars, "borders")
            .iter()
            .filter(|b| {
                if at_war {
                    b["hostile"] == json!(true)
                } else {
                    ints(&b["neighbour_states"])
                        .iter()
                        .any(|t| operation.contains(t))
                }
            })
            .collect();
        let fronts: Vec<i64> = borders
            .iter()
            .flat_map(|b| ints(&b["own_border_states"]))
            .collect();
        // The own border states facing the operation's targets: with an operation a wing flies
        // only from a base there. The war's theatre spans the whole country in a war of
        // neighbours, and a wing on the Rhine counted as near: it tried every Polish region out
        // of range, one failure at a time, before it was rebased (o1n, 18 Nov 2026: of the wings
        // that failed over Poznan's region at war, both were still on Westfalen; from Silesia and
        // East Prussia the same region took fighters and CAS at war at once, airdbg2).
        let facing: HashSet<i64> = borders
            .iter()
            .filter(|b| {
                ints(&b["neighbour_states"])
                    .iter()
                    .any(|t| operation.contains(t))
            })
            .flat_map(|b| ints(&b["own_border_states"]))
            .collect();
        let mut near: HashSet<i64> = fronts.iter().copied().collect();
        if facing.is_empty() {
            near.extend(ints(&plan["war"]["theatre"]));
            near.extend(ints(&plan["war"]["guard_states"]));
        } else {
            near = facing.clone();
        }
        // a wing that waits after a failed try is asked again within hours, not in 3 days (o1l:
        // after one try each, every wing waited and the air check slept for 3 days)
        let mut waiting = false;
        let contact: HashSet<i64> = borders
            .iter()
            .flat_map(|b| ints(&b["neighbour_states"]))
            .collect();
        if let Some(first) = fronts.first().copied() {
            let air = tools.call("hoi4_air", &json!({}))?;
            let mut batch: Vec<(String, &str, i64, bool)> = Vec::new();
            let mut rebases: Vec<(String, i64, &str)> = Vec::new();
            // the planes already put in the rebase batch (its base's free room bounds it)
            let mut batch_planes = 0;
            // a front base that refused a batch is not asked again for 7 days (g17m, 19 Nov
            // 2026: the twelve fighters were sent in one order to a base with room for ten, the
            // game refused it whole, and the same order rested and failed until the war day)
            let refused: HashSet<i64> = state
                .done
                .iter()
                .filter_map(|(k, at)| {
                    let base = k.strip_prefix("airbaseno:")?.parse::<i64>().ok()?;
                    (now.saturating_sub(*at) < 7 * DAY).then_some(base)
                })
                .collect();
            // superiority first: the fighters' order goes before the support it covers (the
            // batch is one mission over one region, the first wing's)
            let mut wings: Vec<&Value> = list(&air, "wings").iter().collect();
            wings
                .sort_by_key(|w| war_mission(text(&w["aircraft_type"])) != Some("air_superiority"));
            for wing in wings {
                let name = text(&wing["wing"]).to_string();
                // a wing training in peace (plan_manage air_idle_step) is free for the war
                let training_only = strings(wing, "missions") == ["training"];
                if wing["standing_by"] != json!(true) && !training_only {
                    state.done.remove(&format!("airidle:{name}"));
                    // M4: a wing sent on a mission and read flying it
                    if state.done.remove(&format!("airsent:{name}")).is_some() {
                        state.done.insert(format!("airflew:{name}"), now);
                    }
                    continue;
                }
                // REVIEW-WAR-LANE M4: a wing whose mission took rests 30 days; read flying it and
                // then standing by again (its mission ended: the target taken, the operation over,
                // its base lost) it is free at once (before, it idled out the 30 days while the
                // check ran every 6 h)
                if wing["standing_by"] == json!(true)
                    && state.done.remove(&format!("airflew:{name}")).is_some()
                {
                    state.unskip("airwing", &name);
                }
                // a wing an `air_plan` entry claims is the entry's while it orders it; one it has
                // left on the ground for AIR_CLAIM_IDLE (its entry full at max_wings, or not due)
                // takes the default mission: 6 fighter/CAS and 3 naval bomber wings stood by all
                // the way to the Polish war (t1939v1, 24 Nov 2026)
                if plan_manage::air_plan_claims(plan, wing) {
                    let since = *state.done.entry(format!("airidle:{name}")).or_insert(now);
                    if now - since < AIR_CLAIM_IDLE {
                        continue;
                    }
                }
                if state.skipped(now, "airwing", &name) {
                    waiting = true;
                    continue;
                }
                // over the front its base lies on, else the first front of the theatre
                let base = wing["air_base"]["state_id"].as_i64();
                // an inland wing joins a running operation (the game refuses it out of range,
                // and the refusal is not asked again for 7 days); without one it stays home
                if base.is_some_and(|b| !near.contains(&b)) && operation.is_empty() {
                    continue;
                }
                let Some(mission) = war_mission(text(&wing["aircraft_type"])) else {
                    continue;
                };
                // an inland wing goes to a front air base first: from its home base the game
                // sets the mission over no region at all (ab2, 18 Nov 2026: 9 German wings
                // "Diverged", region 0, while Poland held the air over the operation)
                // a wing whose mission did not take (out of range: o1c, the He 51s on the Rhine
                // under a theatre that spans the whole country) goes to the front first
                // the operation's regions this wing has not failed over yet, the contact line
                // first (o1k, 18 Nov 2026: every wing was sent over Danzig, the target named most,
                // out of range from its base, while the Lodz region took the same wings by hand)
                let tried = |t: &i64| state.done.contains_key(&format!("airtry:{name}:{t}"));
                let mut untried: Vec<i64> =
                    operation.iter().copied().filter(|t| !tried(t)).collect();
                untried.sort_by_key(|t| !contact.contains(t));
                let far = state.done.contains_key(&format!("airfar:{name}"))
                    || (!operation.is_empty() && untried.is_empty());
                // already moved to a base facing the operation: a refusal there is not the
                // range (o2a: fighters just landed at 66 and 763 failed over Danzig, the rebase
                // to the base they stood at failed and held them 7 days; none flew by day 14):
                // every region is asked again in a day
                let moved = state.done.contains_key(&format!("airmoved:{name}"));
                if far && moved && base.is_some_and(|b| facing.contains(&b)) {
                    let mine = format!("airtry:{name}:");
                    state.done.retain(|k, _| !k.starts_with(&mine));
                    state.done.remove(&format!("airfar:{name}"));
                    state.skip(now, "airwing", &name, DAY);
                    continue;
                }
                if far || (base.is_some_and(|b| !near.contains(&b)) && !operation.is_empty()) {
                    let planes = wing["aircraft"].as_i64().unwrap_or(0);
                    let first_to = rebases.first().map(|r| r.1);
                    let room = first_to.map(|t| base_free(&air, t) - batch_planes);
                    let to = match (first_to, room) {
                        (Some(t), Some(r)) if r >= planes.max(1) => Some(t),
                        (Some(_), _) => None,
                        _ => front_air_base(&air, &facing, &fronts, planes, &refused),
                    };
                    if let Some(to) = to {
                        // the wings for the same front base go in one order, as many as its
                        // free room takes
                        if rebases.len() < AIR_BATCH {
                            rebases.push((name.clone(), to, mission));
                            batch_planes += planes;
                        }
                        continue;
                    }
                    if first_to.is_some() {
                        // the batch's base is full: this wing goes in a later order
                        continue;
                    }
                }
                let state_id = air_target(&borders, &untried, base, first);
                // the wings for the same mission over the same state go in one order (the
                // batch: one selection, one mission click, one region click); every wing order
                // alone cost ~5 s = one game day at speed 3 (qc8: 15 wings, 15 game days)
                if batch
                    .first()
                    .is_none_or(|(_, m, s, _)| *m == mission && *s == state_id)
                    && batch.len() < AIR_BATCH
                {
                    batch.push((name, mission, state_id, contact.contains(&state_id)));
                }
            }
            if !batch.is_empty() {
                let (_, mission, state_id, on_contact) = batch[0].clone();
                let names: Vec<String> = batch.iter().map(|b| b.0.clone()).collect();
                let args = if names.len() == 1 {
                    json!({"wing": names[0], "mission": mission, "state_id": state_id})
                } else {
                    json!({"wings": names, "mission": mission, "state_id": state_id})
                };
                let (ok, why) = state.act(tools, lease, "hoi4_air_mission", args, "am")?;
                // each wing judged by what it flies now (a batch can be partly taken)
                let flying: HashSet<String> = if ok {
                    names.iter().cloned().collect()
                } else {
                    let air = tools.call("hoi4_air", &json!({})).unwrap_or_default();
                    list(&air, "wings")
                        .iter()
                        .filter(|w| {
                            w["standing_by"] == json!(false)
                                && strings(w, "missions").iter().any(|m| m == mission)
                                && w["region"]["id"].is_i64()
                        })
                        .map(|w| text(&w["wing"]).to_string())
                        .collect()
                };
                for name in &names {
                    if flying.contains(name) {
                        state.skip(now, "airwing", name, 30 * DAY);
                        state.done.insert(format!("airsent:{name}"), now);
                        continue;
                    }
                    // a mission the game did not take (read back) tries the next region of the
                    // operation; with none left the wing goes to a front base facing the
                    // operation; a refusal before input (an open event, o1g) only waits.
                    // A region on the contact line is the nearest the operation has: failing
                    // there, the wing is out of range from its base and is rebased at once (o1l:
                    // wings at inland bases failed over Danzig and Poznan alike).
                    // (the tool's own refusal reads "input_readback_failed: ... did not change",
                    // o1m: never counted, so no wing was ever rebased)
                    if (why.contains("Diverged")
                        || why.contains("NotApplied")
                        || why.contains("input_readback_failed"))
                        && !why.contains("events_open")
                    {
                        let moved = state.done.contains_key(&format!("airmoved:{name}"));
                        if operation.contains(&state_id) && (moved || !on_contact) {
                            state.done.insert(format!("airtry:{name}:{state_id}"), now);
                        } else {
                            state.done.insert(format!("airfar:{name}"), now);
                        }
                    }
                    state.skip(now, "airwing", name, DAY / 4);
                }
                return Ok(Some(format!(
                    "air {} wing(s) {mission} over state {state_id} ({}): {ok} {why}",
                    names.len(),
                    names.join(", ")
                )));
            }
            if !rebases.is_empty() {
                let (_, to, mission) = rebases[0].clone();
                let names: Vec<String> = rebases.iter().map(|r| r.0.clone()).collect();
                let args = if names.len() == 1 {
                    json!({"wing": names[0], "state_id": to})
                } else {
                    json!({"wings": names, "state_id": to})
                };
                let (ok, why) = state.act(tools, lease, "hoi4_air_rebase", args, "ar")?;
                if !ok {
                    state.done.insert(format!("airbaseno:{to}"), now);
                }
                // each wing judged by its base now (a batch can be partly taken)
                let moved: HashSet<String> = if ok {
                    names.iter().cloned().collect()
                } else {
                    let air = tools.call("hoi4_air", &json!({})).unwrap_or_default();
                    list(&air, "wings")
                        .iter()
                        .filter(|w| {
                            w["air_base"]["state_id"].as_i64() == Some(to)
                                || w["transfer_to_base_id"].is_i64()
                        })
                        .map(|w| text(&w["wing"]).to_string())
                        .collect()
                };
                for name in &names {
                    let ok = moved.contains(name);
                    // the game takes the mission while the wing is still flying to the new
                    // base (airdbg2, 18 Nov 2026): ask again within hours, not a day later
                    state.skip(now, "airwing", name, if ok { DAY / 8 } else { DAY });
                    if ok {
                        state.done.remove(&format!("airfar:{name}"));
                        state.done.insert(format!("airmoved:{name}"), now);
                        let mine = format!("airtry:{name}:");
                        state.done.retain(|k, _| !k.starts_with(&mine));
                    }
                }
                // the moved wings take their mission in the same call: the game takes it while
                // they fly to the new base, and a mission left to a later tick came a war day
                // or more after the rebase (rd2-rd6, 19 Nov 2026: 6 of 12 fighters flew on
                // war day 1, the 6 rebased ones only from day 3-5)
                // Each wing takes its own mission: one base's batch holds fighters, close air
                // support and naval bombers alike, and the batch's first mission sent for all of
                // them was refused for the others after a 34 s read-back that held the dated
                // declaration a day (t1939n, 27 Nov 2026: air_superiority for 8 wings, 5 of them
                // Stukas and naval bombers, Diverged; Poland declared 09.02 instead of 09.01).
                let mut then = String::new();
                let mut missions: Vec<&str> = Vec::new();
                for (n, _, m) in &rebases {
                    if moved.contains(n) && !missions.contains(m) {
                        missions.push(*m);
                    }
                }
                let mut targets: Vec<i64> = operation.clone();
                targets.sort_by_key(|t| !contact.contains(t));
                let over = air_target(&borders, &targets, Some(to), first);
                for m in missions {
                    let went: Vec<String> = rebases
                        .iter()
                        .filter(|(n, _, wm)| *wm == m && moved.contains(n))
                        .map(|(n, _, _)| n.clone())
                        .collect();
                    let args = if went.len() == 1 {
                        json!({"wing": went[0], "mission": m, "state_id": over})
                    } else {
                        json!({"wings": went, "mission": m, "state_id": over})
                    };
                    let (flew, how) = state.act(tools, lease, "hoi4_air_mission", args, "am")?;
                    if flew {
                        for name in &went {
                            state.skip(now, "airwing", name, 30 * DAY);
                            state.done.insert(format!("airsent:{name}"), now);
                        }
                    }
                    then.push_str(&format!("; then {m} over state {over}: {flew} {how}"));
                }
                return Ok(Some(format!(
                    "air {} wing(s) rebase to front state {to} for {mission} ({}): {ok} {why}{then}",
                    names.len(),
                    names.join(", ")
                )));
            }
        }
        // every wing that could go has gone: look again in 3 days (was set before the first
        // order, so a war's wings left one at a time, three days apart)
        // M4: while a wing flies a mission this step sent, the check looks every 6 h, so one
        // whose mission ended is sent again within the day (the 3 days let it stand by)
        // (a send never read flying within two days is no longer watched)
        state
            .done
            .retain(|k, at| !(k.starts_with("airsent:") && now - *at > 2 * DAY));
        let ours_flying = state
            .done
            .keys()
            .any(|k| k.starts_with("airflew:") || k.starts_with("airsent:"));
        state.skip(
            now,
            "aircheck",
            "x",
            if waiting || ours_flying {
                DAY / 4
            } else {
                3 * DAY
            },
        );
    }
    Ok(None)
}

/// Whether `air.war_missions` sends the wings no `air_plan` entry flies now: `true` at every
/// war hour (and over a prepared operation in peace); `false` never. `"operations"`, and a plan
/// that says nothing (the plan is a prior, not a precondition: a plan without an air key kept
/// every wing on peace training through a whole war, the game's air_wings_without_mission alert
/// standing 29.5 of 33 days), fly while an operation executes or its declaration is being
/// prepared (`plan_operation::executing_any`, `pre_executing`) or, at war, while an own land
/// battle is fought (`hoi4_battles`; unreadable at war counts as fought: unknown is not quiet),
/// so the wings serve the fighting without flying over a quiet border all winter (w155a burned
/// about 1,150 fuel a day that way; with false w189a and w215a kept 7 medium-bomber wings on the
/// ground for the whole West war, and an offensive that never executed kept them there too).
pub(super) fn default_war_missions_on(
    state: &State,
    plan: &Value,
    now: GameHour,
    tools: &dyn Tools,
) -> bool {
    let fighting = || {
        state.war_active
            && tools
                .call("hoi4_battles", &json!({}))
                .map_or(true, |b| b["battles"].as_u64().is_none_or(|n| n > 0))
    };
    match &plan["air"]["war_missions"] {
        Value::Bool(on) => *on,
        Value::String(s) if s != "operations" => false,
        _ => {
            plan_operation::executing_any(state)
                || plan_operation::pre_executing(state, now)
                || fighting()
        }
    }
}

/// The own front air base with room for `planes` (`air_bases[].free`): one across the border from
/// an operation target first, then the most free room.
pub(super) fn front_air_base(
    air: &Value,
    facing: &HashSet<i64>,
    fronts: &[i64],
    planes: i64,
    refused: &HashSet<i64>,
) -> Option<i64> {
    list(air, "air_bases")
        .iter()
        .filter_map(|b| Some((b["state_id"].as_i64()?, b["free"].as_i64().unwrap_or(0))))
        .filter(|(s, _)| !refused.contains(s))
        // with an operation only a base facing it (a base on another front is as far away)
        .filter(|(s, free)| {
            fronts.contains(s)
                && (facing.is_empty() || facing.contains(s))
                && *free >= planes.max(1)
        })
        .max_by_key(|(s, free)| (facing.contains(s), *free))
        .map(|(s, _)| s)
}

/// The free room of the own air base in `state_id` (`air_bases[].free`; 0 when unknown).
pub(super) fn base_free(air: &Value, state_id: i64) -> i64 {
    list(air, "air_bases")
        .iter()
        .find(|b| b["state_id"].as_i64() == Some(state_id))
        .and_then(|b| b["free"].as_i64())
        .unwrap_or(0)
}

/// Target states of the own executing offensives (armies and army groups, from the battle-plan
/// read-back `plan`), most named first: the regions the operation is fought in.
pub(super) fn operation_targets(tools: &dyn Tools) -> Vec<i64> {
    let Ok(read) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        return Vec::new();
    };
    let mut count: Vec<(i64, usize)> = Vec::new();
    // the executing offensives first; drawn ones count too, behind them (o1g: in the
    // declaration tick nothing executed yet and the wings went over France for 30 days)
    let mut drawn: Vec<i64> = Vec::new();
    for row in list(&read, "armies")
        .iter()
        .chain(list(&read, "army_groups").iter())
    {
        for order in list(row, "plan") {
            for off in list(order, "offensives") {
                if off["executing"] != json!(true) {
                    drawn.extend(ints(&off["target"]["states"]));
                    continue;
                }
                for id in ints(&off["target"]["states"]) {
                    match count.iter_mut().find(|c| c.0 == id) {
                        Some(c) => c.1 += 1,
                        None => count.push((id, 1)),
                    }
                }
            }
        }
    }
    count.sort_by_key(|c| std::cmp::Reverse(c.1));
    let mut out: Vec<i64> = count.into_iter().map(|c| c.0).collect();
    for id in drawn {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The state a war wing based in `base` flies over: an operation target across the border its
/// base lies on, else the first operation target, else the first enemy state across its border,
/// else (no enemy states listed) the front state itself.
/// Game hours a wing an `air_plan` entry claims may stand by before it takes the default mission.
pub(super) const AIR_CLAIM_IDLE: GameHour = 2 * DAY;
/// Wings one air mission order takes at most (`hoi4_air_mission` wings).
pub(super) const AIR_BATCH: usize = 12;

pub(super) fn air_target(
    hostile: &[&Value],
    operation: &[i64],
    base: Option<i64>,
    first_front: i64,
) -> i64 {
    let across: Vec<i64> = hostile
        .iter()
        .filter(|b| base.is_some_and(|s| ints(&b["own_border_states"]).contains(&s)))
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    if let Some(t) = operation.iter().find(|t| across.contains(t)) {
        return *t;
    }
    if let Some(t) = operation.first() {
        return *t;
    }
    if let Some(t) = across.first() {
        return *t;
    }
    let first_enemy = hostile
        .iter()
        .find(|b| ints(&b["own_border_states"]).contains(&first_front))
        .and_then(|b| ints(&b["neighbour_states"]).first().copied());
    match base {
        Some(b) if ints_any(hostile, b) => b,
        _ => first_enemy.unwrap_or(first_front),
    }
}

pub(super) fn ints_any(hostile: &[&Value], state: i64) -> bool {
    hostile
        .iter()
        .any(|b| ints(&b["own_border_states"]).contains(&state))
}
