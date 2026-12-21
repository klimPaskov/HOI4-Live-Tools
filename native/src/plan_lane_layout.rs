//! The layout lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.

use super::*;

/// `army_layout`: split the armies by role on day one, as the plan says (strike armies attack,
/// guard armies hold): `[{name_hint, state, templates, count, role, general?,
/// guard_states_in_order?, when?}]`. The first strike entry of a state takes the army standing
/// there; every other entry gets up to `count` divisions of its templates detached from it. One
/// action per step; guards are bound to their first post (they hold, never attack).
pub(super) fn layout_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(entries) = plan["army_layout"].as_array() else {
        return Ok(None);
    };
    // land orders off leave the fronts to the operations' drawn plans; their armies still come
    // from the layout (plan_operation::layout_needed)
    if !land_orders(plan) && !plan_operation::layout_needed(plan) {
        return Ok(None);
    }
    if state.skipped(now, "layout", "all") {
        return Ok(None);
    }
    let mut roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let all_present: HashSet<String> = list(&roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    state
        .layout
        .retain(|_, a| a.is_empty() || all_present.contains(a));
    // every army, the owned ones too: a role an operation names may be carved out of them
    let full: Vec<Value> = list(&roster, "armies").to_vec();
    // a top-up detached for a carved role joins the role's army first
    if let Some(step) = layout_merge_step(state, tools, lease, now, &all_present)? {
        return Ok(Some(step));
    }
    // an army an operation owns is neither marched nor split by the layout
    plan_operation::hide_owned(state, &mut roster);
    let armies = list(&roster, "armies");
    let present = all_present;
    let taken: HashSet<String> = state.layout.values().cloned().collect();
    // A strike role formed away from its state (form_strike_role) marches there once.
    for e in entries {
        let hint = text(&e["name_hint"]);
        let home = e["state"].as_i64().unwrap_or(0);
        let key = format!("layoutformed:{hint}");
        if !state.done.contains_key(&key) || state.skipped(now, "layoutmove", hint) {
            continue;
        }
        let Some(army) = state.layout.get(hint).filter(|a| !a.is_empty()).cloned() else {
            state.done.remove(&key);
            continue;
        };
        let row = armies.iter().find(|a| text(&a["army"]) == army);
        if row.is_none_or(|a| a["main_state"].as_i64() == Some(home)) {
            state.done.remove(&key);
            continue;
        }
        // a march the game keeps refusing (no land route: East Prussia behind the corridor in
        // peace, g17i: 69 refused marches in 20 months) is given up after
        // LAYOUT_TRIES: the role keeps the army where it stands
        if state.done.contains_key(&format!("layout:nomarch:{hint}")) {
            continue;
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_move",
            json!({"army": army, "state_id": home}),
            "lm",
        )?;
        if !ok && layout_failed(state, &format!("march:{hint}")) {
            state.done.insert(format!("layout:nomarch:{hint}"), now);
            state.done.remove(&key);
            return Ok(Some(format!(
                "layout: {army} ({hint}) march to state {home} given up after {LAYOUT_TRIES} refusals ({why}); it stays where it stands"
            )));
        }
        state.skip(now, "layoutmove", hint, if ok { 20 * DAY } else { 3 * DAY });
        return Ok(Some(format!(
            "layout: {army} ({hint}) marches to its state {home}: {ok} {why}"
        )));
    }
    // The layout sends the gather itself while a role an operation names is missing (t1939f/g,
    // left to the armies lane, the 121 loose divisions of the 1939 bookmark were
    // gathered on day 10-20 and no role formed before the war). The roles then carve from it.
    let loose: u64 = list(&roster, "unassigned_by_state")
        .iter()
        .filter_map(|r| r["divisions"].as_u64())
        .sum();
    if loose > 0
        && operation_roles_missing(state, plan)
        && !state.skipped(now, "layoutgather", "all")
        && gather_takes_loose(tools, plan)
    {
        let max = plan["armies"]["max"].as_u64().unwrap_or(24);
        let (ok, why) = state.act(tools, lease, "hoi4_army_gather", json!({"max": max}), "lg")?;
        state.skip(now, "layoutgather", "all", DAY);
        return Ok(Some(format!(
            "layout: the {loose} loose division(s) gathered first: {ok} {why}"
        )));
    }
    for (index, e) in entries.iter().enumerate() {
        let hint = text(&e["name_hint"]).to_string();
        let home = e["state"].as_i64().unwrap_or(0);
        if hint.is_empty()
            || state.layout.contains_key(&hint)
            || state
                .done
                .contains_key(&format!("layout:impossible:{hint}"))
            || state.skipped(now, "layoutentry", &hint)
        {
            continue;
        }
        if !e["when"].is_null() && !layout_when_open(state, tools, e, now) {
            continue;
        }
        // The army standing in the entry's state that no other role holds yet.
        let base = armies
            .iter()
            .filter(|a| a["main_state"].as_i64() == Some(home))
            .map(|a| text(&a["army"]).to_string())
            .find(|n| !taken.contains(n));
        // No free army there yet but loose divisions stand in the state (a fresh 1936 start
        // has none in armies): make the army first; the next step binds or detaches from it.
        // A state whose loose divisions cannot be made an army (they share a province with an
        // army, shakedown: Somaliland refused 40 times) is given up after
        // LAYOUT_TRIES failures: its roles then bind or detach from the armies standing there,
        // and the armies stage folds the loose divisions into one of them.
        let no_create = state.done.contains_key(&format!("layout:nocreate:{home}"));
        if base.is_none() && unassigned_in(&roster, home) > 0 && !no_create {
            if state.skipped(now, "layoutcreate", &home.to_string()) {
                continue;
            }
            // The gather is the working route: while the game shows its unassigned-divisions
            // alert, one hoi4_army_gather (armies step) takes every loose division into a
            // formation with room or a new army, and this entry binds the army standing in its
            // state afterwards. A state-by-state create was refused first and the gather then
            // did the work (g17c: army_create in states 5 and 66 NotApplied,
            // selection_mismatch / selection_unavailable, the gather right after Verified).
            if gather_takes_loose(tools, plan) {
                plan_manage::note(
                    state,
                    "armies",
                    format!(
                        "layout {hint}: the loose divisions in state {home} go to the gather \
                         (the game's unassigned alert is shown); the entry binds the army there \
                         afterwards"
                    ),
                );
                state.skip(now, "layoutcreate", &home.to_string(), DAY);
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_create",
                json!({"state_id": home}),
                "lc",
            )?;
            if ok {
                state.layout_fails.remove(&format!("create:{home}"));
            } else if held_back(&why) {
                // the ledger did not send it: no try was made, so none is counted
                state.skip(now, "layoutcreate", &home.to_string(), DAY);
                continue;
            } else {
                state.skip(now, "layoutcreate", &home.to_string(), 2 * DAY);
                if layout_failed(state, &format!("create:{home}")) {
                    state.done.insert(format!("layout:nocreate:{home}"), now);
                    return Ok(Some(format!(
                        "layout: army creation in {home} given up after {LAYOUT_TRIES} failures ({why}); its roles use the armies standing there"
                    )));
                }
            }
            return Ok(Some(format!(
                "layout: army created in {home} for {hint}: {ok} {why}"
            )));
        }
        let first_strike = text(&e["role"]) == "strike"
            && !entries[..index]
                .iter()
                .any(|x| x["state"].as_i64() == Some(home) && text(&x["role"]) == "strike");
        if first_strike {
            let Some(base) = base else {
                if let Some(step) =
                    form_strike_role(state, tools, plan, lease, now, e, &hint, &full)?
                {
                    return Ok(Some(step));
                }
                continue;
            };
            state.layout.insert(hint.clone(), base.clone());
            return Ok(Some(format!("layout: {base} is {hint}")));
        }
        // Detach from the state's first strike army (or any army standing there).
        let parent = entries[..index]
            .iter()
            .filter(|x| x["state"].as_i64() == Some(home) && text(&x["role"]) == "strike")
            .filter_map(|x| state.layout.get(text(&x["name_hint"])))
            .find(|a| present.contains(*a))
            .cloned()
            .or(base);
        let Some(parent) = parent else {
            // no army stands in the role's state: a role an operation names is carved out of the
            // armies the start gives (a bookmark's few large armies), wherever they stand
            if plan_operation::names_army(plan, &hint) {
                if let Some(step) =
                    form_strike_role(state, tools, plan, lease, now, e, &hint, &full)?
                {
                    return Ok(Some(step));
                }
            }
            continue;
        };
        // The parent's division count: a pick that would take all of them binds the army itself
        // (the game keeps a lone division in its army: J_guard's detach went out 10 times).
        let parent_size = armies
            .iter()
            .find(|a| text(&a["army"]) == parent)
            .and_then(|a| a["division_count"].as_u64())
            .unwrap_or(0) as usize;
        let parent_has_role = taken.contains(&parent);
        let detail = tools.call("hoi4_supply", &json!({"army": parent}))?;
        let templates: Vec<String> = strings(e, "templates");
        let count = e["count"].as_u64().unwrap_or(1) as usize;
        let pick: Vec<String> = list(&detail, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == parent)
            .filter(|d| templates.iter().any(|t| t == text(&d["template"])))
            .filter_map(|d| d["id"].as_str().map(str::to_string))
            .take(count)
            .collect();
        if pick.is_empty() {
            // Nothing of those templates here: the role stays empty (never retried).
            state.layout.insert(hint.clone(), String::new());
            continue;
        }
        if parent_size > 0 && pick.len() >= parent_size {
            if parent_has_role {
                // Taking them all would empty another role's army: this role stays empty.
                state.layout.insert(hint.clone(), String::new());
                state.done.insert(format!("layout:impossible:{hint}"), now);
                continue;
            }
            state.layout.insert(hint.clone(), parent.clone());
            bind_guard_post(state, e, &parent);
            return Ok(Some(format!(
                "layout: {parent} is {hint} (all its {parent_size} division(s) fit the role)"
            )));
        }
        // the layout carving an operation's own army out of another army that operation owns is
        // the operation's assembly, not another step's order (it27b: Army 2 was
        // named North Strike and owned before the layout split it, every detach for Gondar Group,
        // South Force and the guards was refused and 28 divisions stood in one army)
        let carve = state.op_owned.contains_key(&parent) && plan_operation::names_army(plan, &hint);
        let was = state.op_acting;
        state.op_acting = was || carve;
        let sent = state.act(
            tools,
            lease,
            "hoi4_army_detach",
            json!({"army": parent, "divisions": pick}),
            "la",
        );
        state.op_acting = was;
        let (ok, why) = sent?;
        if !ok && held_back(&why) {
            // the ledger did not send it: no try was made, so none is counted
            state.skip(now, "layoutentry", &hint, DAY);
            continue;
        }
        if !ok {
            // Only this role waits: the other roles go on (one failing detach skipped the whole
            // layout and fed the retry storm, shakedown).
            state.skip(now, "layoutentry", &hint, 2 * DAY);
            if layout_failed(state, &format!("detach:{hint}")) {
                state.layout.insert(hint.clone(), String::new());
                state.done.insert(format!("layout:impossible:{hint}"), now);
                return Ok(Some(format!(
                    "layout: {hint} given up after {LAYOUT_TRIES} failed detaches from {parent} ({why})"
                )));
            }
            return Ok(Some(format!(
                "layout: detach for {hint} from {parent}: {ok} {why}"
            )));
        }
        let after = tools.call("hoi4_armies", &json!({"threat": false}))?;
        let new = list(&after, "armies")
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .find(|n| !present.contains(n));
        let Some(new) = new else {
            state.skip(now, "layoutentry", &hint, DAY);
            return Ok(Some(format!(
                "layout: detach for {hint} from {parent}: no new army seen"
            )));
        };
        state.layout.insert(hint.clone(), new.clone());
        bind_guard_post(state, e, &new);
        let formed = format!(
            "layout: {} divisions of {parent} -> {new} ({hint}): {ok} {why}",
            pick.len()
        );
        // its general in the same step: the formed army is ready for its order at once
        state.last_ok = None;
        let general = layout_general(state, tools, lease, now, list(&after, "armies"), e)?;
        return Ok(Some(match general {
            Some(g) => format!("{formed}; {g}"),
            None => formed,
        }));
    }
    // a carved role below its share takes more of its templates from the next donor
    if let Some(step) = layout_top_up(state, tools, plan, lease, now, &full)? {
        return Ok(Some(step));
    }
    // the pool the roles were carved from is held to its commander's limit the same day
    if let Some(step) = layout_pool_step(state, tools, plan, lease, now)? {
        return Ok(Some(step));
    }
    // Generals named by the layout, only where the army has none (no reassignment churn).
    for e in entries {
        if let Some(line) = layout_general(state, tools, lease, now, armies, e)? {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// The general the layout names for a role's army, where the army has none (see the layout step's
/// last pass). Also run in the step that forms the army: a formed army without its general takes
/// no hold and no front (Armee Oberrhein, 16 divisions carved out of Armee West
/// Nord, stood as "Army 2" with no general and no order for the whole leg while the layout step's
/// later passes never came: 4 idle divisions stacked in one province on every read).
pub(super) fn layout_general(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    armies: &[Value],
    e: &Value,
) -> Result<Option<String>> {
    let hint = text(&e["name_hint"]);
    let general = text(&e["general"]);
    let Some(army) = state.layout.get(hint).filter(|a| !a.is_empty()).cloned() else {
        return Ok(None);
    };
    // a general refused before (not offered now, or command power short) is not asked
    // again here: the command step gives the army the best available general meanwhile,
    // once, and nobody swaps it later (pr1: Guderian and Hoth asked every 5 days for two
    // years while their armies stood without any general)
    if general.is_empty()
        || state.skipped(now, "layoutgen", &army)
        || state.skipped(now, "cgenx", general)
    {
        return Ok(None);
    }
    let row = armies.iter().find(|a| text(&a["army"]) == army);
    // a general who leads another formation already is not moved: the game
    // would take him from it (a general is chosen once, never churned);
    // the command step gives this army the best free general instead
    let leads_other = armies
        .iter()
        .find(|a| text(&a["army"]) != army && a["commander"].as_str() == Some(general))
        .map(|a| text(&a["army"]).to_string());
    if let (Some(other), true) = (leads_other, row.is_some_and(|a| a["commander"].is_null())) {
        state.skip(now, "layoutgen", &army, 30 * DAY);
        plan_manage::note(
            state,
            "layout_general",
            format!("{general} leads {other} already and is not moved to {army}: the command step gives {army} the best free general"),
        );
        return Ok(None);
    }
    if row.is_some_and(|a| a["commander"].is_null()) {
        // a general whose army role the game hides now is not given the army: the game
        // would take him off again (g92b: Hoth, hidden until a focus, verified on Armee
        // Pommern and gone the same day); the command step fills the vacancy meanwhile
        if let Ok(read) = tools.call("hoi4_commanders", &json!({})) {
            let hidden = list(&read, "commanders")
                .iter()
                .find(|c| text(&c["name"]) == general)
                .cloned()
                .filter(|c| !plan_formations::role_visible(state, tools, c, now));
            if let Some(c) = hidden {
                state.skip(now, "layoutgen", &army, DAY);
                plan_manage::note(
                    state,
                    "layout_general",
                    format!(
                        "{general} is not given {army}: the game hides his army role until {}",
                        c["visible_when"]
                    ),
                );
                return Ok(None);
            }
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": army, "general": general}),
            "lg",
        )?;
        if !ok {
            let wait = match plan_military::code(&why) {
                "unknown_commander" | "commander_unavailable" => 60,
                "insufficient_command_power" => plan_military::cp_wait_days(&why),
                _ => 30,
            };
            state.skip(now, "cgenx", general, wait * DAY);
        }
        state.skip(
            now,
            "layoutgen",
            &army,
            if ok { 365 * DAY } else { 5 * DAY },
        );
        return Ok(Some(format!(
            "layout general {general} -> {army}: {ok} {why}"
        )));
    }
    Ok(None)
}

/// Once the roles an operation names stand, an army without a role above its commander's limit
/// gives the surplus to a new army (`hoi4_army_split`, as the armies step does), inside the
/// layout's own day-one burst: the armies step sits behind the operations and their air in
/// every tick before a war (t1939i: the pool Army 1 kept 28 of 24 divisions from
/// 14 August to the war; the monitor's army_over_limit row stayed open 12 days).
pub(super) fn layout_pool_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !plan["armies"].is_object()
        || plan["army_layout"].as_array().is_none_or(|v| v.is_empty())
        || operation_roles_missing(state, plan)
    {
        return Ok(None);
    }
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let full = list(&roster, "armies");
    let cfg = &plan["armies"];
    let max = cfg["max"].as_u64().unwrap_or(24);
    let roles: HashSet<String> = state.layout.values().cloned().collect();
    let volunteer = |n: &str| {
        state
            .op_owned
            .get(n)
            .is_some_and(|o| o.starts_with("volunteers:"))
    };
    // AN ARMY OF A ROLE OR AN OPERATION OVER ITS COMMANDER'S LIMIT splits its surplus off into a
    // free army (S1936:
    // Heinrici's army of op_poland held 46 of 24 for months while Manstein held 4: the armies
    // step hides an operation's armies and this step skipped them)
    for a in full {
        let name = text(&a["army"]).to_string();
        if name.is_empty()
            || !(roles.contains(&name) || state.op_owned.contains_key(&name))
            || volunteer(&name)
            || state.skipped(now, "layoutpool", &name)
        {
            continue;
        }
        let count = a["division_count"].as_u64().unwrap_or(0);
        let cap = command_cap(&a["division_limit"], max, cfg);
        if count <= cap {
            continue;
        }
        // the split-off army is no operation's: it is free for own soil, or the straggler rule
        // joins it to a line army with room (the guard lets an over-limit split through)
        let chunk = (count - cap).clamp(1, 19);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_split",
            json!({"army": name, "count": chunk, "over_limit": true}),
            "lp",
        )?;
        if !ok {
            state.skip(now, "layoutpool", &name, 2 * DAY);
        }
        return Ok(Some(format!(
            "layout: {name} holds {count} of {cap}: {chunk} split off into a free army: {ok} {why}"
        )));
    }
    for a in full {
        let name = text(&a["army"]).to_string();
        if name.is_empty()
            || roles.contains(&name)
            || state.op_owned.contains_key(&name)
            || state.skipped(now, "layoutpool", &name)
        {
            continue;
        }
        let count = a["division_count"].as_u64().unwrap_or(0);
        let cap = command_cap(&a["division_limit"], max, cfg);
        if count <= cap {
            // A leaderless pool within limits takes no order (the game takes battle-plan orders
            // only from an army led by a general, and generals who lead nothing are not read):
            // its divisions go to the holds, guard roles first, then roles no operation owns,
            // the army with the most room first (s7m: Army 1, 24 divisions, stood
            // with no general and no order through the declaration).
            let ordered = !list(a, "plan").is_empty()
                || a["battle_plan_orders"].as_i64().unwrap_or(0) > 0
                || a["defensive_orders"].as_i64().unwrap_or(0) > 0;
            if count == 0 || !a["commander"].is_null() || ordered || a["army_group"].is_string() {
                continue;
            }
            let guard = |army: &str| {
                state.layout.iter().any(|(h, x)| {
                    x == army
                        && list(plan, "army_layout").iter().any(|e| {
                            text(&e["name_hint"]) == h.as_str() && text(&e["role"]) == "guard"
                        })
                })
            };
            let mut room: Vec<(bool, u64, String)> = full
                .iter()
                .filter(|r| {
                    let n = text(&r["army"]);
                    roles.contains(n)
                        && !state.op_owned.contains_key(n)
                        && !r["commander"].is_null()
                })
                .filter_map(|r| {
                    let n = text(&r["army"]).to_string();
                    let cap = command_cap(&r["division_limit"], max, cfg);
                    let left = cap.saturating_sub(r["division_count"].as_u64().unwrap_or(0));
                    (left > 0).then(|| (guard(&n), left, n))
                })
                .collect();
            room.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.cmp(&x.1)));
            let Some((_, left, into)) = room.into_iter().next() else {
                continue;
            };
            let ids: Vec<String> = strings(a, "divisions")
                .into_iter()
                .take(left.min(18) as usize)
                .collect();
            if ids.is_empty() {
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_detach",
                json!({"army": name, "divisions": ids, "into": into}),
                "lp",
            )?;
            if !ok {
                state.skip(now, "layoutpool", &name, 2 * DAY);
            }
            return Ok(Some(format!(
                "layout: {name} has no general and no order: {} division(s) to the hold {into}: {ok} {why}",
                ids.len()
            )));
        }
        let chunk = (count - cap).clamp(1, 19);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_split",
            json!({"army": name, "count": chunk, "over_limit": true}),
            "lp",
        )?;
        if !ok {
            state.skip(now, "layoutpool", &name, 2 * DAY);
        }
        return Ok(Some(format!(
            "layout: {name} holds {count} of {cap}: {chunk} split off: {ok} {why}"
        )));
    }
    Ok(None)
}

/// Game days a strike role of `army_layout` that no operation names waits for an army to stand in
/// its state before it is formed from another army.
pub(super) const LAYOUT_FORM_WAIT_DAYS: i64 = 30;

/// A role with no army in its state is formed out of the armies the start gives. A role an
/// operation names is formed AT ONCE, in the peace days before its operation's prepare (a
/// bookmark start gives a few oversized armies and the war 18 days later: t1939c,
/// Armee Süd, Armee West Nord and the Panzergruppen never formed while the 30-day wait ran and the
/// operations went on without them after their own 14-day wait); a strike role no operation names
/// waits LAYOUT_FORM_WAIT_DAYS for an army to stand there (the gather may bring one).
///
/// Which divisions: the role's `templates`, nearest its state first, from every army that does not
/// hold them for a role of its own (armies without a role, and roles whose templates do not list
/// them: armour standing in an infantry army goes to the armour role, never the other way). How
/// many: a role no operation names takes its `count`; an operation's role takes its share of
/// those divisions (split evenly between the operation roles still forming that want them), at
/// least `count`, at most the plan's `armies.max` (the armies step then holds every army to its
/// commander's limit). One detach from the donor that gives the most; an army without a role
/// whose divisions all fit is bound whole; the rest of the share comes from the next donor
/// ([`layout_top_up`]). The formed army then marches to the role's state (the layout's march).
#[allow(clippy::too_many_arguments)]
pub(super) fn form_strike_role(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    entry: &Value,
    hint: &str,
    full: &[Value],
) -> Result<Option<String>> {
    let named = plan_operation::names_army(plan, hint);
    if !named {
        let since = *state
            .done
            .entry(format!("layoutwait:{hint}"))
            .or_insert(now);
        if now.saturating_sub(since) < LAYOUT_FORM_WAIT_DAYS * DAY {
            return Ok(None);
        }
    }
    if state.skipped(now, "layoutentry", hint) {
        return Ok(None);
    }
    // nearest first needs the own states' centres (in peace no other step may have read them)
    if let Some(home) = entry["state"].as_i64() {
        if !state.centers.contains_key(&(home as i32)) {
            let me = plan_operation::player(tools, plan);
            plan_operation::learn_centres(state, tools, &[me]);
        }
    }
    let cands = layout_candidates(state, tools, plan, entry, hint, full, None)?;
    if cands.is_empty() {
        // an operation's role looks again the next game day (a start's divisions may stand in no
        // army yet: t1939e waited 10 days per role behind a refused gather)
        state.skip(now, "layoutentry", hint, if named { DAY } else { 10 * DAY });
        return Ok(None);
    }
    let count = entry["count"].as_u64().unwrap_or(1).max(1) as usize;
    let need = if named {
        let mut gates: HashMap<String, bool> = HashMap::new();
        for x in list(plan, "army_layout") {
            if !x["when"].is_null() {
                let open = layout_when_open(state, tools, x, now);
                gates.insert(text(&x["name_hint"]).to_string(), open);
            }
        }
        let open = |x: &Value| gates.get(text(&x["name_hint"])).copied().unwrap_or(true);
        // what each army holds of each template now (the formations ahead of this one in their
        // operation are served first: see role_target)
        let held = tools
            .call("hoi4_supply", &json!({"summary": false}))
            .unwrap_or(Value::Null);
        let have = |army: &str, template: &str| {
            list(&held, "divisions")
                .iter()
                .filter(|d| text(&d["army"]) == army && text(&d["template"]) == template)
                .count()
        };
        let (target, quota) = role_target(state, plan, entry, hint, &cands, &open, &have);
        state
            .done
            .insert(format!("layouttarget:{hint}"), target as GameHour);
        for (t, q) in &quota {
            state
                .done
                .insert(format!("layoutquota:{hint}\u{1}{t}"), *q as GameHour);
        }
        state.done.insert(format!("layoutquota:{hint}"), now);
        target
    } else {
        count
    };
    // the role's share of each template (role_target): nearest first, never past its quota
    let cands = match state.done.get(&format!("layoutquota:{hint}")) {
        Some(_) if named => quota_filter(&cands, &layout_quota(state, hint)),
        _ => cands,
    };
    if cands.is_empty() {
        // every candidate goes to a formation ahead of this one in its operation: looked at again
        // the next game day (the operation's own assembly and the layout no longer race for them);
        // meanwhile the role does not count as missing, so it holds up no other step
        state.done.insert(format!("layoutshare0:{hint}"), now);
        state.skip(now, "layoutentry", hint, DAY);
        return Ok(None);
    }
    state.done.remove(&format!("layoutshare0:{hint}"));
    let (donor, pick) = best_donor(&cands, need);
    let donor_size = full
        .iter()
        .find(|a| text(&a["army"]) == donor)
        .and_then(|a| a["division_count"].as_u64())
        .unwrap_or(0) as usize;
    let taken: HashSet<String> = state.layout.values().cloned().collect();
    if donor_size > 0 && pick.len() >= donor_size {
        if taken.contains(&donor) {
            // a role's army keeps at least one division of its own
            state.skip(now, "layoutentry", hint, 3 * DAY);
            return Ok(None);
        }
        // an army without a role whose divisions all fit: the role takes it whole
        state.layout.insert(hint.to_string(), donor.clone());
        if !named {
            state.done.insert(format!("layoutformed:{hint}"), now);
        }
        state.done.insert(format!("layoutcarved:{hint}"), now);
        return Ok(Some(format!(
            "layout: {donor} is {hint} (all its {donor_size} division(s) fit the role)"
        )));
    }
    // one detach moves at most DETACH_MAX divisions (the tool's bound); the top-up takes the rest
    let mut pick = pick;
    pick.truncate(DETACH_MAX);
    let before: HashSet<String> = full.iter().map(|a| text(&a["army"]).to_string()).collect();
    // ONE DESTINATION PER ARMY: a donor an operation's assembly moved divisions of
    // within CLAIM_HOLD is carved later, not pulled two ways on the same days
    if let Some(by) = plan_operation::claimed_elsewhere(state, &[donor.as_str()], "layout", now) {
        state.skip(now, "layoutentry", hint, DAY);
        state.op_notes.insert(
            format!("layout:claim:{hint}"),
            format!(
                "layout: forming {hint} from {donor} waits, {by} moves its divisions these days"
            ),
        );
        return Ok(None);
    }
    state.op_notes.remove(&format!("layout:claim:{hint}"));
    let (ok, why) = layout_detach(state, tools, plan, lease, hint, &donor, &pick, "lf")?;
    if ok {
        plan_operation::claim_army(state, &donor, "layout", now);
    }
    // a detach the game took in part still made the role's army: bind it, the top-up fills it
    // (t1939f: 2 of 14 divisions moved, the role was then given up while its army stood there)
    let partial = if ok {
        None
    } else {
        new_army(tools, &before, &taken)?
    };
    if let Some(new) = partial {
        state.layout.insert(hint.to_string(), new.clone());
        state.done.insert(format!("layoutcarved:{hint}"), now);
        if !named {
            state.done.insert(format!("layoutformed:{hint}"), now);
        }
        return Ok(Some(format!(
            "layout: {hint} formed in part from {donor} -> {new} ({why}); the top-up takes the rest"
        )));
    }
    if !ok {
        if held_back(&why) {
            state.skip(now, "layoutentry", hint, DAY);
            return Ok(None);
        }
        state.skip(now, "layoutentry", hint, 3 * DAY);
        if layout_failed(state, &format!("form:{hint}")) {
            state.layout.insert(hint.to_string(), String::new());
            state.done.insert(format!("layout:impossible:{hint}"), now);
            return Ok(Some(format!(
                "layout: forming {hint} given up after {LAYOUT_TRIES} failed detaches ({why})"
            )));
        }
        return Ok(Some(format!(
            "layout: forming {hint} from {donor}: {ok} {why}"
        )));
    }
    let Some(new) = new_army(tools, &before, &taken)? else {
        state.skip(now, "layoutentry", hint, DAY);
        return Ok(Some(format!(
            "layout: forming {hint} from {donor}: no new army seen"
        )));
    };
    state.layout.insert(hint.to_string(), new.clone());
    // an operation's role is taken to its line by the operation's own front; a role no operation
    // names marches to its state (the layout's march)
    if !named {
        state.done.insert(format!("layoutformed:{hint}"), now);
    }
    state.done.insert(format!("layoutcarved:{hint}"), now);
    Ok(Some(format!(
        "layout: {hint} formed from {} division(s) of {donor} -> {new} (target {need}{})",
        pick.len(),
        if named {
            ", a role of an operation"
        } else {
            ""
        }
    )))
}

/// A carved role below its target (`layouttarget:`) takes the rest from the next donor: one
/// detach, then the new army joins the role's army ([`layout_merge_step`]). Given up once no
/// donor has its templates.
pub(super) fn layout_top_up(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    full: &[Value],
) -> Result<Option<String>> {
    for e in list(plan, "army_layout") {
        let hint = text(&e["name_hint"]);
        let (Some(target), Some(army)) = (
            state.done.get(&format!("layouttarget:{hint}")).copied(),
            state.layout.get(hint).filter(|a| !a.is_empty()).cloned(),
        ) else {
            continue;
        };
        if state.done.contains_key(&format!("layouttopped:{hint}"))
            || plan_operation::sizes_army(state, &army)
            || state.skipped(now, "layouttop", hint)
            || state
                .done
                .keys()
                .any(|k| k.starts_with(&format!("layoutmerge:{hint}\u{1}")))
        {
            continue;
        }
        let size = full
            .iter()
            .find(|a| text(&a["army"]) == army)
            .and_then(|a| a["division_count"].as_u64())
            .unwrap_or(0) as GameHour;
        if size == 0 || size >= target {
            continue;
        }
        let cands = layout_candidates(state, tools, plan, e, hint, full, Some(&army))?;
        // a donor without a role gives at most all but one (the game keeps a lone division in
        // its army); a role's army keeps more than it gives
        let usable: Vec<Cand> = cands
            .into_iter()
            .filter(|(d, _, _, _)| d != &army && !plan_operation::sizes_army(state, d))
            .collect();
        // the top-up keeps to the role's share of each template too (layoutquota:)
        let usable = if state.done.contains_key(&format!("layoutquota:{hint}")) {
            let mut quota = layout_quota(state, hint);
            // what the role's army already holds counts against its quota
            for d in list(
                &tools.call("hoi4_supply", &json!({"army": army}))?,
                "divisions",
            ) {
                if let Some(q) = quota.get_mut(text(&d["template"])) {
                    *q = q.saturating_sub(1);
                }
            }
            quota_filter(&usable, &quota)
        } else {
            usable
        };
        if usable.is_empty() {
            state.done.insert(format!("layouttopped:{hint}"), now);
            continue;
        }
        let (donor, mut pick) = best_donor(&usable, (target - size) as usize);
        let donor_size = full
            .iter()
            .find(|a| text(&a["army"]) == donor)
            .and_then(|a| a["division_count"].as_u64())
            .unwrap_or(0) as usize;
        if pick.len() >= donor_size {
            pick.truncate(donor_size.saturating_sub(1));
        }
        pick.truncate(DETACH_MAX);
        if pick.is_empty() {
            state.done.insert(format!("layouttopped:{hint}"), now);
            continue;
        }
        let taken: HashSet<String> = state.layout.values().cloned().collect();
        let before: HashSet<String> = full.iter().map(|a| text(&a["army"]).to_string()).collect();
        let (ok, why) = layout_detach(state, tools, plan, lease, hint, &donor, &pick, "lt")?;
        if !ok {
            state.skip(
                now,
                "layouttop",
                hint,
                if held_back(&why) { DAY } else { 3 * DAY },
            );
            if !held_back(&why) && layout_failed(state, &format!("top:{hint}")) {
                state.done.insert(format!("layouttopped:{hint}"), now);
            }
            return Ok(Some(format!(
                "layout: top-up of {hint} ({army}, {size}/{target}) from {donor}: {ok} {why}"
            )));
        }
        let Some(new) = new_army(tools, &before, &taken)? else {
            state.skip(now, "layouttop", hint, DAY);
            return Ok(Some(format!(
                "layout: top-up of {hint} from {donor}: no new army seen"
            )));
        };
        state
            .done
            .insert(format!("layoutmerge:{hint}\u{1}{new}"), now);
        return Ok(Some(format!(
            "layout: top-up of {hint} ({army}, {size}/{target}): {} division(s) of {donor} -> {new}, joining {army} next",
            pick.len()
        )));
    }
    Ok(None)
}

/// A top-up army detached for a role joins the role's army (one merge per step).
pub(super) fn layout_merge_step(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    present: &HashSet<String>,
) -> Result<Option<String>> {
    let Some(k) = state
        .done
        .keys()
        .find(|k| k.starts_with("layoutmerge:"))
        .cloned()
    else {
        return Ok(None);
    };
    let (hint, source) = k["layoutmerge:".len()..]
        .split_once('\u{1}')
        .map(|(h, s)| (h.to_string(), s.to_string()))
        .unwrap_or_default();
    let target = state.layout.get(&hint).cloned().unwrap_or_default();
    if target.is_empty() || !present.contains(&source) || !present.contains(&target) {
        state.done.remove(&k);
        return Ok(None);
    }
    if state.skipped(now, "layoutmerge", &hint) {
        return Ok(None);
    }
    let was = state.op_acting;
    state.op_acting = true;
    let sent = state.act(
        tools,
        lease,
        "hoi4_army_merge",
        json!({"source": source, "target": target}),
        "lm2",
    );
    state.op_acting = was;
    let (ok, why) = sent?;
    if ok || (!held_back(&why) && layout_failed(state, &format!("merge:{hint}"))) {
        state.done.remove(&k);
    } else {
        state.skip(now, "layoutmerge", &hint, DAY);
    }
    Ok(Some(format!(
        "layout: {source} joins {target} ({hint}): {ok} {why}"
    )))
}

/// The most divisions one `hoi4_army_detach` moves (the tool refuses more).
pub(super) const DETACH_MAX: usize = 18;

/// The detach of a layout role: an operation's own role carved out of an army an operation owns
/// is that operation's assembly (the guard lets it through).
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_detach(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    hint: &str,
    donor: &str,
    pick: &[String],
    tag: &str,
) -> Result<(bool, String)> {
    let carve = state.op_owned.contains_key(donor) && plan_operation::names_army(plan, hint);
    let was = state.op_acting;
    state.op_acting = was || carve;
    let sent = state.act(
        tools,
        lease,
        "hoi4_army_detach",
        json!({"army": donor, "divisions": pick}),
        tag,
    );
    state.op_acting = was;
    sent
}

/// The army that appeared after a detach: on the full roster, not there before and held by no
/// role (the game reuses a renamed army's old name, and a roster with the owned armies hidden
/// made an old army look new: t1939c bound Armee Süd, Armee West Nord and Panzergruppe Ost all to
/// "Army 4").
pub(super) fn new_army(
    tools: &dyn Tools,
    before: &HashSet<String>,
    taken: &HashSet<String>,
) -> Result<Option<String>> {
    let after = tools.call("hoi4_armies", &json!({"threat": false}))?;
    Ok(list(&after, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .find(|n| !before.contains(n) && !taken.contains(n)))
}

/// The divisions a role may take, nearest its state first: (donor army, division id, squared
/// distance). From every army except `own` and the armies whose role lists the same template;
/// an army an operation owns gives only to a role an operation names.
pub(super) fn layout_candidates(
    state: &State,
    tools: &dyn Tools,
    plan: &Value,
    entry: &Value,
    hint: &str,
    full: &[Value],
    own: Option<&str>,
) -> Result<Vec<Cand>> {
    let templates = strings(entry, "templates");
    if templates.is_empty() {
        return Ok(Vec::new());
    }
    let named = plan_operation::names_army(plan, hint);
    let home = entry["state"].as_i64();
    let gather = text(&plan["armies"]["gather_into"]).to_string();
    let gather = state.layout.get(&gather).cloned().unwrap_or(gather);
    let role_of: HashMap<&str, &str> = state
        .layout
        .iter()
        .filter(|(_, a)| !a.is_empty())
        .map(|(h, a)| (a.as_str(), h.as_str()))
        .collect();
    let mut out = Vec::new();
    for a in full {
        let name = text(&a["army"]);
        if name.is_empty() || Some(name) == own {
            continue;
        }
        if state.op_owned.contains_key(name) && !named {
            continue;
        }
        // a role keeps the templates its own entry lists
        let keeps: Vec<String> = role_of
            .get(name)
            .and_then(|h| {
                list(plan, "army_layout")
                    .iter()
                    .find(|x| text(&x["name_hint"]) == *h)
            })
            .map(|x| strings(x, "templates"))
            .unwrap_or_default();
        let wanted: Vec<&String> = templates.iter().filter(|t| !keeps.contains(t)).collect();
        // a role's army above its own size gives the surplus of its own templates too (t1939d,
        // the bookmark's gathered army of 96 was bound as Armee Pommern and kept
        // every infantry division, so Armee Mitte and Armee Süd never formed and no war began)
        let size = a["division_count"].as_u64().unwrap_or(0) as usize;
        let own_size = role_of
            .get(name)
            .map(|h| own_role_size(state, plan, h, a))
            .unwrap_or(usize::MAX);
        let surplus = size.saturating_sub(own_size);
        if wanted.is_empty() && surplus == 0 {
            continue;
        }
        let detail = tools.call("hoi4_supply", &json!({"army": name}))?;
        let mut spare: Vec<Cand> = Vec::new();
        for d in list(&detail, "divisions") {
            let template = text(&d["template"]);
            if text(&d["army"]) != name || !templates.iter().any(|t| t == template) {
                continue;
            }
            let Some(id) = d["id"].as_str() else { continue };
            let at = d["state_id"]
                .as_i64()
                .or(d["state"].as_i64())
                .or(a["main_state"].as_i64());
            let mut dist = plan_military::state_distance(state, at, home);
            if at.is_some() && at == home {
                dist = 0.0;
            }
            // the gather army gives first among equals (it holds the new divisions)
            if name != gather {
                dist += 1e-6;
            }
            let row = (name.to_string(), id.to_string(), dist, template.to_string());
            if wanted.iter().any(|t| *t == template) {
                out.push(row);
            } else {
                spare.push(row);
            }
        }
        spare.sort_by(|x, y| x.2.total_cmp(&y.2));
        spare.truncate(surplus);
        out.extend(spare);
    }
    out.sort_by(|x, y| x.2.total_cmp(&y.2));
    Ok(out)
}

/// The divisions role `hint`'s own army keeps: its formed target (`layouttarget:`), else the
/// plan's `armies.max` held to the army's commander limit (`division_limit`).
pub(super) fn own_role_size(state: &State, plan: &Value, hint: &str, row: &Value) -> usize {
    if let Some(t) = state.done.get(&format!("layouttarget:{hint}")) {
        return (*t).max(1) as usize;
    }
    let cap = plan["armies"]["max"].as_u64().unwrap_or(24).max(1);
    let limit = row["division_limit"]
        .as_u64()
        .filter(|l| *l > 0)
        .unwrap_or(cap);
    cap.min(limit) as usize
}

/// A layout candidate: (donor army, division id, squared distance to the role's state, template).
pub(super) type Cand = (String, String, f64, String);

/// The divisions an operation's role aims at, and its share of each template. The formations
/// listed before it in its operation take what they still lack first (`have`: what an army holds
/// of a template now), the same order the operation's own assembly fills them in; then a
/// formation that names its count of the template takes what it still lacks; a template it names
/// no count of is split between the operation roles still forming that want it (this one
/// included; a role whose `when` holds now counts: `owner:` clauses are read from the game) in
/// proportion to their formations' counts (1 when none named). At least the role's `count`, at
/// most the plan's `armies.max` (default 24); a role whose share is 0 waits.
/// (t1939h/i: Panzergruppe Nord's `when` kept it out of the split, so Panzergruppe
/// Ost took all 7 Panzer-Divisionen and Nord never formed.)
#[allow(clippy::too_many_arguments)]
pub(super) fn role_target(
    state: &State,
    plan: &Value,
    entry: &Value,
    hint: &str,
    cands: &[Cand],
    open: &dyn Fn(&Value) -> bool,
    have: &dyn Fn(&str, &str) -> usize,
) -> (usize, HashMap<String, usize>) {
    let templates = strings(entry, "templates");
    // the formations listed before this one in its operation (the plan's main weight first)
    let ahead: Vec<&Value> = formations_ahead(plan, hint);
    let ahead_hints: HashSet<&str> = ahead.iter().map(|f| text(&f["army"])).collect();
    let others: Vec<&Value> = list(plan, "army_layout")
        .iter()
        .filter(|x| {
            let h = text(&x["name_hint"]);
            h != hint
                && !h.is_empty()
                && !ahead_hints.contains(h)
                && !state.layout.contains_key(h)
                && !state.done.contains_key(&format!("layout:impossible:{h}"))
                && plan_operation::names_army(plan, h)
                && open(x)
        })
        .collect();
    let mut quota = HashMap::new();
    for t in &templates {
        let available = cands.iter().filter(|c| &c.3 == t).count();
        if available == 0 {
            continue;
        }
        // FIRST WHAT THE FORMATIONS AHEAD STILL LACK: the operation's own assembly fills its
        // formations in the plan's order, so a later role sharing the same free divisions made
        // the outcome a race of steps (p126a/p129a: the same three loose mobile
        // divisions joined Army 7 in one run and formed a three-division Panzergruppe Nord in the
        // other, by which step got the setup tick; Warsaw fell on W+12 against W+23)
        let lack: usize = ahead
            .iter()
            .map(|f| {
                let want = f["divisions"][t.as_str()].as_u64().unwrap_or(0) as usize;
                let name = text(&f["army"]);
                let army = state.layout.get(name).map(String::as_str).unwrap_or(name);
                want.saturating_sub(have(army, t))
            })
            .sum();
        let available = available.saturating_sub(lack);
        if available == 0 {
            quota.insert(t.clone(), 0);
            continue;
        }
        // a formation that names its count of the template takes what it still lacks of it,
        // before the formations after it (scarce armour makes one full thrust, not two thin ones)
        if let Some(want) = formation_count(plan, hint, t) {
            let army = state.layout.get(hint).map(String::as_str).unwrap_or(hint);
            quota.insert(t.clone(), available.min(want.saturating_sub(have(army, t))));
            continue;
        }
        let mine = formation_weight(plan, hint, t);
        let all: usize = mine
            + others
                .iter()
                .filter(|x| strings(x, "templates").contains(t))
                .map(|x| formation_weight(plan, text(&x["name_hint"]), t))
                .sum::<usize>();
        quota.insert(t.clone(), (available * mine).div_ceil(all.max(1)));
    }
    let cap = plan["armies"]["max"].as_u64().unwrap_or(24).max(1) as usize;
    let count = entry["count"].as_u64().unwrap_or(1).max(1) as usize;
    let total: usize = quota.values().sum();
    (total.max(count).min(cap), quota)
}

/// The formations listed before `hint` in the first operation that names it as a formation
/// (none when no operation names it).
pub(super) fn formations_ahead<'p>(plan: &'p Value, hint: &str) -> Vec<&'p Value> {
    for op in list(plan, "operations") {
        let fs = list(op, "formations");
        if let Some(i) = fs.iter().position(|f| text(&f["army"]) == hint) {
            return fs[..i].iter().collect();
        }
    }
    Vec::new()
}

/// How many divisions of `template` the operation formation of `hint` asks for (its
/// `divisions` map), 1 when it names none.
pub(super) fn formation_weight(plan: &Value, hint: &str, template: &str) -> usize {
    formation_count(plan, hint, template).map_or(1, |n| n.max(1))
}

/// The count of `template` the operation formation of `hint` names in its `divisions`, if any.
pub(super) fn formation_count(plan: &Value, hint: &str, template: &str) -> Option<usize> {
    list(plan, "operations")
        .iter()
        .flat_map(|op| list(op, "formations").iter())
        .find(|f| text(&f["army"]) == hint)
        .and_then(|f| f["divisions"][template].as_u64())
        .map(|n| n as usize)
}

/// A role's template quota as role_target stored it (`layoutquota:HINT\u{1}TEMPLATE`).
pub(super) fn layout_quota(state: &State, hint: &str) -> HashMap<String, usize> {
    let prefix = format!("layoutquota:{hint}\u{1}");
    state
        .done
        .iter()
        .filter_map(|(k, v)| {
            k.strip_prefix(&prefix)
                .map(|t| (t.to_string(), *v as usize))
        })
        .collect()
}

/// The candidates within the quota, nearest first (a template without a quota: none).
pub(super) fn quota_filter(cands: &[Cand], quota: &HashMap<String, usize>) -> Vec<Cand> {
    let mut used: HashMap<&str, usize> = HashMap::new();
    cands
        .iter()
        .filter(|c| {
            let n = used.entry(c.3.as_str()).or_insert(0);
            *n += 1;
            *n <= quota.get(&c.3).copied().unwrap_or(0)
        })
        .cloned()
        .collect()
}

/// Whether an army_layout entry's `when` holds now: none; `owner:<state>=<TAG>` as the game shows
/// the state's owner; any other predicate as the plan's predicates read it (e.g. `capitulated:POL`
/// or `controls_state:10`: an occupied state keeps its owner until a peace, so an owner clause on a
/// conquered state never opens while the enemy's allies fight on, w150a: four West
/// armies gated on owner:10=GER never formed).
pub(super) fn layout_when_open(
    state: &mut State,
    tools: &dyn Tools,
    e: &Value,
    now: GameHour,
) -> bool {
    if e["when"].is_null() {
        return true;
    }
    let Some(rest) = text(&e["when"]).strip_prefix("owner:") else {
        return judge(state, tools, &e["when"], now).is_true();
    };
    let (id, tag) = rest.split_once('=').unwrap_or(("0", ""));
    tools
        .call("hoi4_states", &json!({"query": id.trim()}))
        .map(|v| {
            text(&list(&v, "states").first().cloned().unwrap_or_default()["owner"]) == tag.trim()
        })
        .unwrap_or(false)
}

/// The donor giving the most of the `need` nearest candidates, with its picks (nearest first).
pub(super) fn best_donor(cands: &[Cand], need: usize) -> (String, Vec<String>) {
    let nearest = &cands[..need.min(cands.len())];
    let mut by: Vec<(String, usize, usize)> = Vec::new();
    for (i, (d, _, _, _)) in nearest.iter().enumerate() {
        match by.iter_mut().find(|(n, _, _)| n == d) {
            Some(row) => row.1 += 1,
            None => by.push((d.clone(), 1, i)),
        }
    }
    by.sort_by_key(|(_, n, first)| (std::cmp::Reverse(*n), *first));
    let donor = by.first().map(|r| r.0.clone()).unwrap_or_default();
    // the donor's own nearest divisions, up to the need (not only those in the global nearest)
    let pick: Vec<String> = cands
        .iter()
        .filter(|(d, _, _, _)| *d == donor)
        .map(|(_, id, _, _)| id.clone())
        .take(need)
        .collect();
    (donor, pick)
}

/// The army_layout entry whose role `army` plays.
pub(super) fn layout_entry<'p>(state: &State, plan: &'p Value, army: &str) -> Option<&'p Value> {
    list(plan, "army_layout").iter().find(|e| {
        state
            .layout
            .get(text(&e["name_hint"]))
            .is_some_and(|a| a == army)
    })
}

/// Whether the war step may send `army` into state `id`: an army without a layout role goes
/// anywhere; a role goes only to its own state, its `axis`, its `guard_states_in_order` and the
/// states its tasks cover (`covers`).
pub(super) fn layout_allows(state: &State, plan: &Value, army: &str, id: i32) -> bool {
    let Some(e) = layout_entry(state, plan, army) else {
        return true;
    };
    e["state"].as_i64() == Some(i64::from(id))
        || list(e, "axis")
            .iter()
            .chain(list(e, "guard_states_in_order"))
            .chain(list(e, "covers"))
            .any(|v| v.as_i64() == Some(i64::from(id)))
}

/// Failures a layout item may have before it is given up.
pub(super) const LAYOUT_TRIES: u32 = 3;

/// The answer of `State::act` when the failure ledger held the order back: nothing was sent.
/// A hold (`skipped: held:`, the game refused it and nothing it meets changed) counts as a failed
/// try, so an item the game keeps refusing is still given up.
pub(super) fn held_back(why: &str) -> bool {
    why.starts_with("skipped:") && !why.starts_with("skipped: held:")
}

/// The war step's held back: the ledger's, and the executor's own holds (`own_hold`).
pub(super) fn war_held_back(why: &str) -> bool {
    held_back(why) || own_hold(why)
}

/// WAR-LANE REVIEW H3: a refusal the executor raised itself before any
/// input (State::act's guards: the move budget, an owner's claim, a landing, a detachment, a
/// deferral, combat, a recall, an empty order). Nothing reached the game: the lane's next army
/// may act this turn (before, these ended the war step and its main armies got no order).
pub(super) fn own_hold(why: &str) -> bool {
    const OWN: [&str; 9] = [
        "move_held:",
        "owned_by_",
        "held_by_landing",
        "[detachment_held]",
        "detachment_held",
        "deferred:",
        "in_combat:",
        "recalled:",
        "no_divisions:",
    ];
    OWN.iter().any(|p| why.starts_with(p))
}

/// Count one failure of layout item `key`; true when it reached LAYOUT_TRIES (and is reset).
pub(super) fn layout_failed(state: &mut State, key: &str) -> bool {
    let n = state.layout_fails.entry(key.to_string()).or_default();
    *n += 1;
    if *n >= LAYOUT_TRIES {
        state.layout_fails.remove(key);
        return true;
    }
    false
}

/// A guard role's army guards the first state of its `guard_states_in_order`.
pub(super) fn bind_guard_post(state: &mut State, entry: &Value, army: &str) {
    if text(&entry["role"]) == "guard" {
        if let Some(post) = list(entry, "guard_states_in_order")
            .first()
            .and_then(Value::as_i64)
        {
            state.war_guard.insert(army.to_string(), post as i32);
        }
    }
}

/// `army_layout` names: each army bound to a role takes the role's name once, so the cards,
/// hoi4_armies and the plan all say "North_strike" instead of "Army 1" (spectators and players
/// read the plan's names). One rename per step; a refused name is not tried again for 30 days.
/// Runs apart from `layout_step`'s skip timer: a failed detach must not keep the names back.
pub(super) fn layout_names_step(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // ONE NAME PER ARMY (P2-o36: a merge bound "Armee Mitte" and "Armee Pommern"
    // to one army and it was renamed back and forth 40 times in four minutes): an army two
    // role names are bound to keeps its current name
    let mut bound: HashMap<&str, usize> = HashMap::new();
    for (hint, army) in &state.layout {
        if !army.is_empty() && !hint.starts_with("echelon:") {
            *bound.entry(army.as_str()).or_insert(0) += 1;
        }
    }
    let mut renames: Vec<(String, String)> = state
        .layout
        .iter()
        .filter(|(hint, army)| !army.is_empty() && hint != army)
        .filter(|(_, army)| bound.get(army.as_str()).copied().unwrap_or(0) == 1)
        // an operation's second echelon is kept in the same memory under `echelon:<op>:<army>`:
        // that key is no role name (w163b: "layout: Army 2 renamed
        // echelon:op_lowlands:Armee Pommern: false owned_by_operation")
        .filter(|(hint, _)| !hint.starts_with("echelon:"))
        .filter(|(hint, _)| !state.skipped(now, "layoutname", hint))
        .map(|(hint, army)| (hint.clone(), army.clone()))
        .collect();
    // TWO ARMIES NEVER CARRY ONE NAME (a 1936 bed: a volunteer split left a 1-division army
    // named like the 18-division one; the exercise state read by that name was unreadable and 28
    // assignments went to the wrong army): the roster is read at least once a game day for it
    if renames.is_empty() && state.skipped(now, "layoutdup", "roster") {
        return Ok(None);
    }
    renames.sort();
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    state.skip(now, "layoutdup", "roster", DAY);
    if let Some(line) = unshare_name(state, tools, lease, &roster, now)? {
        return Ok(Some(line));
    }
    let present: HashSet<String> = list(&roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    for (hint, army) in renames {
        // The army is gone (the layout step drops it), or another army has the name already.
        if !present.contains(&army) || present.contains(&hint) {
            state.skip(now, "layoutname", &hint, DAY);
            continue;
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_rename",
            json!({"army": army, "name": hint}),
            "ln",
        )?;
        // the verdict is the army's own read-back: the army holding the divisions it held
        // before the order carries the new name (a 1936 bed: the receipt closed NotApplied 66 ms
        // after the post while the game took the name; the plan's role kept the old name)
        let ok = ok || renamed_by_divisions(tools, &roster, &army, &hint)?;
        if ok {
            state.army_renamed(&army, &hint);
        } else {
            state.skip(now, "layoutname", &hint, 30 * DAY);
        }
        return Ok(Some(format!("layout: {army} renamed {hint}: {ok} {why}")));
    }
    Ok(None)
}

/// The divisions of the roster's army named `army` (None when no one army carries the name).
fn divisions_of(roster: &Value, army: &str) -> Option<Vec<String>> {
    let rows: Vec<&Value> = list(roster, "armies")
        .iter()
        .filter(|a| text(&a["army"]) == army)
        .collect();
    match rows.as_slice() {
        [one] => Some(
            list(one, "divisions")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        _ => None,
    }
}

/// Whether a fresh roster shows the army that held `army`'s divisions (by `before`) now named
/// `name`: an army is its divisions, not its name. Nothing known (no divisions) = false.
fn renamed_by_divisions(tools: &dyn Tools, before: &Value, army: &str, name: &str) -> Result<bool> {
    let Some(divs) = divisions_of(before, army).filter(|d| !d.is_empty()) else {
        return Ok(false);
    };
    let now = tools.call("hoi4_armies", &json!({"threat": false}))?;
    Ok(list(&now, "armies").iter().any(|a| {
        text(&a["army"]) == name
            && list(a, "divisions")
                .iter()
                .filter_map(Value::as_str)
                .any(|d| divs.iter().any(|x| x == d))
    }))
}

/// A name no row of `roster` (armies or army groups) carries: `base` and a number, cut so the
/// whole stays within the game's name box (`NAME_CHARS`).
fn free_name(roster: &Value, base: &str) -> Option<String> {
    let taken: HashSet<&str> = list(roster, "armies")
        .iter()
        .map(|a| text(&a["army"]))
        .chain(
            list(roster, "army_groups")
                .iter()
                .map(|g| text(&g["army_group"])),
        )
        .collect();
    (2..100).find_map(|k| {
        let tail = format!(" {k}");
        let room = NAME_CHARS.saturating_sub(tail.chars().count());
        let head: String = base
            .chars()
            .take(room)
            .collect::<String>()
            .trim_end()
            .to_string();
        let n = format!("{head}{tail}");
        (!taken.contains(n.as_str())).then_some(n)
    })
}

/// The game's name box keeps this many characters (hoi4_army_rename refuses longer names).
const NAME_CHARS: usize = 20;

/// ONE NAME, ONE ARMY: when the roster shows a name carried by more than one army, the army with
/// the most divisions keeps it (the plan's role is that army) and one other is renamed to a free
/// name, addressed by a division it holds (its identity). One rename per step; a refused one waits
/// a day. The row says which army (by division), the name and the answer.
fn unshare_name(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    roster: &Value,
    now: GameHour,
) -> Result<Option<String>> {
    let mut by_name: std::collections::BTreeMap<&str, Vec<&Value>> =
        std::collections::BTreeMap::new();
    for a in list(roster, "armies") {
        by_name.entry(text(&a["army"])).or_default().push(a);
    }
    for (name, mut rows) in by_name
        .into_iter()
        .filter(|(n, r)| !n.is_empty() && r.len() > 1)
    {
        if state.skipped(now, "layoutdup", name) {
            continue;
        }
        rows.sort_by_key(|a| std::cmp::Reverse(list(a, "divisions").len()));
        let Some((other, div)) = rows[1..].iter().find_map(|a| {
            list(a, "divisions")
                .first()
                .and_then(Value::as_str)
                .map(|d| (*a, d.to_string()))
        }) else {
            continue;
        };
        let Some(new) = free_name(roster, name) else {
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_rename",
            json!({"army": name, "name": new, "division": div}),
            "ln",
        )?;
        if !ok {
            state.skip(now, "layoutdup", name, DAY);
        }
        return Ok(Some(format!(
            "layout: two armies named {name}: the one holding {div} ({} divisions) renamed {new}: {ok} {why}",
            list(other, "divisions").len()
        )));
    }
    Ok(None)
}
