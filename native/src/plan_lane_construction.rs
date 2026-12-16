//! The construction lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// `construction_plan`: ordered items `{id?, order, building, state, province?, path?, from_state?,
/// to_state?, when, priority?}` queued once each when `when` holds: a date ("1936.01.01"),
/// `province_controlled:<id>`, `state_fully_controlled:<id>` or `owner:<state>=<TAG>`. Supply
/// lines are then raised by the supply-first rule. One item per step, in peace and at war. An
/// item is remembered as queued by its `id` (else its `order`), also across a restart.
pub(super) fn construction_plan_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(items) = plan["construction_plan"].as_array() else {
        return Ok(None);
    };
    let key_of = |item: &Value| {
        item_id(item).map_or_else(
            || format!("order:{}", item["order"].as_i64().unwrap_or(-1)),
            |id| format!("id:{id}"),
        )
    };
    // A given-up item comes back only when the plan revised it.
    for item in items {
        let key = key_of(item);
        if state
            .plan_blocked
            .get(&key)
            .is_some_and(|row| row["item"] != *item)
        {
            state.plan_blocked.remove(&key);
            state.plan_tries.remove(&key);
        }
    }
    // An item the game refused for land not controlled waits on the control of land: while the
    // wars' control (each war's enemy states controlled and the own states occupied) reads the
    // same as at the refusal, it rests again without a send; a change lets it try
    let held: Vec<String> = items
        .iter()
        .map(key_of)
        .filter(|k| {
            state.done.contains_key(&format!("{CONTROL_HOLD}{k}"))
                && !state.skipped(now, "cplan", k)
        })
        .collect();
    if !held.is_empty() {
        let sig = tools
            .call("hoi4_wars", &json!({}))
            .ok()
            .and_then(|w| control_signature(&w));
        for k in held {
            let hk = format!("{CONTROL_HOLD}{k}");
            if sig.is_some() && state.done.get(&hk).copied() == sig {
                state.skip_game(now, "cplan", &k, 2 * DAY);
            } else {
                state.done.remove(&hk);
            }
        }
    }
    let pending = |state: &State, item: &Value| {
        let key = key_of(item);
        !state.plan_built.contains_key(&key)
            && !state.plan_blocked.contains_key(&key)
            && !state.skipped(now, "cplan", &key)
    };
    // Nothing left to queue: no reads at all (in peace this step runs every tick).
    if !items.iter().any(|item| pending(state, item)) {
        return Ok(None);
    }
    let me = text(&tools.call("hoi4_overview", &json!({}))?["player"]).to_string();
    let mut provinces_of: HashMap<i64, Value> = HashMap::new();
    let mut detail = |state_id: i64| -> Value {
        provinces_of
            .entry(state_id)
            .or_insert_with(|| {
                tools
                    .call("hoi4_states", &json!({"query": state_id.to_string()}))
                    .map(|v| list(&v, "states").first().cloned().unwrap_or_default())
                    .unwrap_or_default()
            })
            .clone()
    };
    for item in items {
        if !pending(state, item) {
            continue;
        }
        let order = item["order"].as_i64().unwrap_or(-1);
        let key = key_of(item);
        let label = item_id(item).unwrap_or_else(|| format!("#{order}"));
        let home = item["state"]
            .as_i64()
            .or_else(|| item["to_state"].as_i64())
            .unwrap_or(0);
        let when = text(&item["when"]);
        let due = if let Some(p) = when.strip_prefix("province_controlled:") {
            let p: i64 = p.trim().parse().unwrap_or(0);
            list(&detail(home), "provinces")
                .iter()
                .any(|r| r["province"].as_i64() == Some(p) && text(&r["controller"]) == me)
        } else if let Some(id) = when.strip_prefix("state_fully_controlled:") {
            let row = detail(id.trim().parse().unwrap_or(0));
            let all = list(&row, "provinces");
            !all.is_empty() && all.iter().all(|r| text(&r["controller"]) == me)
        } else if let Some(rest) = when.strip_prefix("owner:") {
            let (id, tag) = rest.split_once('=').unwrap_or(("0", ""));
            text(&detail(id.trim().parse().unwrap_or(0))["owner"]) == tag.trim()
        } else if let Some(at) = date_hour(when) {
            now >= at
        } else if item["when"].is_null() || (item["when"].is_string() && when.is_empty()) {
            true
        } else {
            // any other predicate (a text atom or an object): judged like every plan `when`;
            // before, an object `when` read as empty text and was due at once
            judge(state, tools, &item["when"], now).is_true()
        };
        if !due {
            continue;
        }
        // the technologies the building needs: waiting for them spends no tries
        if let Some(missing) = missing_tech(state, tools, item, now) {
            state.skip(now, "cplan", &key, 7 * DAY);
            state
                .plan_waits
                .insert(key.clone(), format!("{label} waits for {missing}"));
            continue;
        }
        state.plan_waits.remove(&key);
        let building = text(&item["building"]);
        let (tool, args) = if building == "rail_way" || building == "railway" {
            let path: Vec<i64> = list(item, "path")
                .iter()
                .filter_map(Value::as_i64)
                .collect();
            // The item's purpose is railway supply to its target: a start that is no own
            // railway node (no hub, port or capital) is replaced by the nearest own node over
            // own land, since the game re-uses existing track on the way.
            // An end is sent only when the item names it (a province of its path, else a
            // state id); state 0 is no state and the tool refuses it. A missing start is the
            // nearest own node (from_nearest_node); a missing target cannot be guessed.
            let state_of = |k: &str| item[k].as_i64().filter(|s| *s > 0);
            let mut a = json!({"from_nearest_node": true});
            // `legs: true`: the plan names the two ends of an operation's supply axis; the tool
            // lays the own-controlled part of the way and the item is sent again every
            // `leg_days` until the railway reaches the target
            if item["legs"] == json!(true) {
                a["leg"] = json!(true);
            }
            if let (Some(f), Some(t)) = (path.first(), path.last()) {
                a["from_province"] = json!(f);
                a["to_province"] = json!(t);
            } else {
                // no start named: the tool takes the own node nearest the target (a start in
                // the target's own state would be a line of no length)
                if let Some(s) = state_of("from_state") {
                    a["from_state"] = json!(s);
                }
                if let Some(s) = state_of("to_state").or(Some(home).filter(|s| *s > 0)) {
                    a["to_state"] = json!(s);
                }
            }
            if a.get("to_province").is_none() && a.get("to_state").is_none() {
                let why = "invalid_arguments: the railway item names no target (no path, no \
                           to_state, no state): add the target state or the path's provinces";
                item_failed(state, item, &key, &label, why, now);
                return Ok(Some(format!(
                    "construction plan {label} rail_way: false {why}"
                )));
            }
            ("hoi4_railway_build", a)
        } else {
            let mut a = json!({"building": building, "state_id": home});
            if let Some(p) = item["province"].as_i64() {
                a["province_id"] = json!(p);
            }
            ("hoi4_construction_add", a)
        };
        // The plan's other pending items of the same building in the same state (one item per
        // level: cp_ab_42_1 .. cp_ab_42_5) go in the same order as its count: sent one level at a
        // time they were the same order to the same state twice within days (t1939l/t1939m,
        // 24 Nov 2026: 7 of 10 duplicate-action issues were air base levels of one state).
        let mut args = args;
        let siblings: Vec<String> = if tool == "hoi4_construction_add" {
            same_order_siblings(items, item, &key_of, |k| {
                !state.plan_built.contains_key(k)
                    && !state.plan_blocked.contains_key(k)
                    && !state.skipped(now, "cplan", k)
            })
        } else {
            Vec::new()
        };
        if !siblings.is_empty() {
            args["count"] = json!(1 + siblings.len());
        }
        let (ok, why) = state.act(tools, lease, tool, args, "cp")?;
        for k in &siblings {
            if ok {
                state.plan_built.insert(k.clone(), now);
                state.plan_tries.remove(k);
            } else {
                // they rest with the item that led the order and go again with it
                state.skip(now, "cplan", k, 2 * DAY);
            }
        }
        let legs = item["legs"] == json!(true) && tool == "hoi4_railway_build";
        let leg_wait = item["leg_days"].as_i64().unwrap_or(LEG_DAYS).max(1) * DAY;
        if legs && (ok || why.starts_with("leg_built")) {
            // a leg laid, or the own part of the way already laid: the next leg later
            state.plan_tries.remove(&key);
            state.skip(now, "cplan", &key, leg_wait);
        } else if ok || (legs && why.starts_with("railway_complete")) {
            state.plan_built.insert(key.clone(), now);
            state.plan_tries.remove(&key);
        } else {
            // a refusal by the game's own state rests on game time; a transient failure (a
            // covered click, a torn read) may go again on wall time in a still game
            if passing_failure(&why) {
                state.skip(now, "cplan", &key, 2 * DAY);
            } else {
                state.skip_game(now, "cplan", &key, 2 * DAY);
            }
            if matches!(
                why.split(':').next().unwrap_or("").trim(),
                "route_not_controlled" | "end_not_controlled"
            ) {
                if let Some(sig) = tools
                    .call("hoi4_wars", &json!({}))
                    .ok()
                    .and_then(|w| control_signature(&w))
                {
                    state.done.insert(format!("{CONTROL_HOLD}{key}"), sig);
                }
            }
            item_failed(state, item, &key, &label, &why, now);
            // the other items of the order share the leader's verdict whatever it was: its rest,
            // its tries and its give-up, so they stay one order and one try is one order (w126a:
            // three refinery items of one state rested two days each while the leader rested a
            // week, split off, and the game's refusal was met nine times instead of three)
            let blocked = state.plan_blocked.get(&key).cloned();
            let tries = state.plan_tries.get(&key).cloned();
            let lead = skip_key("cplan", &key);
            let until = state.bad.get(&lead).copied();
            let set = state.bad_set.get(&lead).copied();
            for k in &siblings {
                if let Some(b) = &blocked {
                    // the row keeps the sibling's own item: a row naming the leader's item reads
                    // as "the plan revised it" on the next tick and the sibling came back at once
                    let mut row = b.clone();
                    if let Some(own) = items.iter().find(|i| key_of(i) == *k) {
                        row["item"] = own.clone();
                    }
                    state.plan_blocked.insert(k.clone(), row);
                    state.plan_tries.remove(k);
                    continue;
                }
                match &tries {
                    Some(t) => state.plan_tries.insert(k.clone(), t.clone()),
                    None => state.plan_tries.remove(k),
                };
                let mine = skip_key("cplan", k);
                if let Some(u) = until {
                    state.bad.insert(mine.clone(), u);
                }
                if let Some(at) = set {
                    state.bad_set.insert(mine, at);
                }
            }
        }
        return Ok(Some(format!(
            "construction plan {label} {building} in {home}: {ok} {why}"
        )));
    }
    if !state.plan_waits.is_empty() {
        let mut waits: Vec<String> = state.plan_waits.values().cloned().collect();
        waits.sort();
        plan_manage::note(state, "construction_plan", waits.join("; "));
    }
    Ok(None)
}

/// The keys of the `construction_plan` items after `item` that one order can carry with it: the
/// same building in the same state, no province, path or `requires` of their own, the same
/// `when`, still pending (`pending`). At most 9 (an order queues at most 10 levels).
pub(super) fn same_order_siblings(
    items: &[Value],
    item: &Value,
    key_of: &dyn Fn(&Value) -> String,
    pending: impl Fn(&str) -> bool,
) -> Vec<String> {
    let alone =
        |i: &Value| i["province"].is_null() && i["path"].is_null() && i["requires"].is_null();
    if !alone(item) || item["state"].as_i64().is_none() {
        return Vec::new();
    }
    let me = key_of(item);
    items
        .iter()
        .filter(|i| {
            i["building"] == item["building"]
                && i["state"] == item["state"]
                && i["when"] == item["when"]
                && alone(i)
        })
        .map(key_of)
        .filter(|k| *k != me && pending(k))
        .take(9)
        .collect()
}

/// The first technology of a `construction_plan` item's `requires` (one key or a list) that is
/// not researched yet; None when all are, when the item names none, or when the research read
/// fails (the item then goes ahead and the game's refusal is the answer).
pub(super) fn missing_tech(
    state: &mut State,
    tools: &dyn Tools,
    item: &Value,
    now: GameHour,
) -> Option<String> {
    let wanted: Vec<String> = match &item["requires"] {
        Value::String(k) if !k.trim().is_empty() => vec![k.trim().to_string()],
        Value::Array(keys) => keys
            .iter()
            .filter_map(Value::as_str)
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect(),
        _ => return None,
    };
    wanted
        .into_iter()
        .find(|k| judge(state, tools, &json!(format!("tech_researched:{k}")), now) == Truth::False)
}

/// `State::done` prefix of an item held on the control of land (the control signature it met).
pub(crate) const CONTROL_HOLD: &str = "cplan_ctl:";

/// The control of land as the wars read shows it: each war's enemy states controlled and owned,
/// and the own states occupied; a hash (as a `GameHour`-typed memory value). None in peace: land
/// then changes hands by events the wars read does not show, so the game-day rest alone holds.
pub(crate) fn control_signature(wars: &Value) -> Option<GameHour> {
    use std::hash::{Hash, Hasher};
    let list = wars["wars"].as_array().filter(|l| !l.is_empty())?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for w in list {
        w["enemy_land"].to_string().hash(&mut h);
    }
    wars["occupied_own_states"].to_string().hash(&mut h);
    Some((h.finish() >> 2) as GameHour)
}

/// Failed attempts after which a `construction_plan` item is given up and reported.
pub(super) const PLAN_ITEM_TRIES: u32 = 3;
/// Game days between two legs of a `legs` railway item (`leg_days`).
pub(super) const LEG_DAYS: i64 = 14;

/// A `construction_plan` order failed. A wait the game will lift by itself (the order held by
/// the failure ledger, an end or the land between not controlled yet) costs nothing; a refusal that no retry can
/// change gives the item up at once; any other failure counts, and the third gives it up. A
/// given-up item is reported (urgent feed change and alarm `construction_item_blocked`) so the
/// player or a plan revision picks another way to the same purpose, and is never sent again
/// until the plan's item changes.
pub(super) fn item_failed(
    state: &mut State,
    item: &Value,
    key: &str,
    label: &str,
    why: &str,
    now: GameHour,
) {
    let code = why.split(':').next().unwrap_or("").trim();
    // the land between is not held yet: the item waits for it, the tries are not spent
    // a hold (the game refused it and nothing it meets has changed) is a try that failed: it
    // counts towards giving the item up; the ledger's other skips sent nothing and do not
    if (why.starts_with("skipped:") && !why.starts_with("skipped: held:"))
        || matches!(
            code,
            "end_not_controlled" | "route_not_controlled" | "leg_built"
        )
    {
        return;
    }
    let hopeless = matches!(
        code,
        "unknown_state" | "province_not_in_state" | "invalid_arguments" | "use_railway_tool"
    );
    let tries = {
        let entry = state
            .plan_tries
            .entry(key.to_string())
            .or_insert((0, String::new()));
        entry.0 += 1;
        entry.1 = why.to_string();
        entry.0
    };
    if !hopeless && tries < PLAN_ITEM_TRIES {
        // a refused item rests a week per failure before the next try: sent again on the next
        // tick it met the same refusal (t1939l/t1939m, 24 Nov 2026: an anti-air building in a
        // state with no free slot, 14 s of mouse input each, retried unchanged in the last days
        // before the declaration)
        state.skip(now, "cplan", key, 7 * DAY * GameHour::from(tries));
        return;
    }
    state.plan_tries.remove(key);
    let detail = json!({"item": label, "building": item["building"], "tries": tries,
        "why": why, "game_hour": now,
        "next": "pick another way to the same purpose: another start or a shorter line, a port, \
                 trucks (war.motorization), or a hub; revise the item to try it again"});
    state.plan_blocked.insert(
        key.to_string(),
        json!({"at": now, "why": why, "tries": tries, "item": item}),
    );
    crate::watch::feed().note(crate::watch::CONSTRUCTION_BLOCKED, true, detail.clone());
    state
        .strategy
        .news
        .push(json!({"kind": crate::watch::CONSTRUCTION_BLOCKED, "detail": detail}));
}

/// The first supply line (supply hub or railway) that stands behind a line of another kind, by
/// its 0-based queue index.
pub(super) fn supply_line_to_raise(lines: &[Value]) -> Option<usize> {
    let supply = |l: &Value| {
        l["line_kind"] == json!("railway") || l["building"]["building_id"] == json!("supply_node")
    };
    let first_other = lines.iter().position(|l| !supply(l))?;
    lines
        .iter()
        .enumerate()
        .skip(first_other + 1)
        .find(|(_, l)| supply(l))
        .map(|(i, _)| i)
}

/// Buildings that share a state's building slots: one state is "full" for all.
pub(super) const SHARED_SLOT_BUILDINGS: [&str; 7] = [
    "arms_factory",
    "industrial_complex",
    "dockyard",
    "synthetic_refinery",
    "fuel_silo",
    "rocket_site",
    "nuclear_reactor",
];
/// Slot readings older than this are read again before they are trusted.
pub(super) const SLOT_READING_AGE: GameHour = 3 * DAY;
/// States read with one hoi4_state_slots call per tick.
pub(super) const PROBE_BATCH: usize = 4;

pub(super) fn full_key(building: &str, id: i64) -> String {
    if SHARED_SLOT_BUILDINGS.contains(&building) {
        format!("slots:{id}")
    } else {
        format!("{building}:{id}")
    }
}

/// How a refused construction_add is understood.
#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    /// no free slot / not allowed / nothing changed: the state is full for a while
    Full,
    /// some of `count` were queued before the rest failed: try one at a time
    Partial,
    /// a pop-up or event blocks input: nothing is wrong with the state
    Blocked,
    /// anything else (missed click, torn read): try this state again soon
    Transient,
}
pub(super) fn refusal(why: &str) -> Refusal {
    // the in-process path answers with the game's own construction check (refused_by_game_check):
    // the same verdict as the mouse path's disabled slot, so the same rest (w126a: 23 refusals
    // read as transient and asked again every 6 hours)
    if why.contains("no_free_slot_or_not_allowed")
        || why.starts_with("NotApplied")
        || why.starts_with("refused_by_game_check")
    {
        Refusal::Full
    } else if why.starts_with("Diverged") {
        Refusal::Partial
    } else if why.contains("ui_blocked") || why.contains("events_open") {
        Refusal::Blocked
    } else {
        Refusal::Transient
    }
}

pub(super) fn plain(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ä' => 'a',
            'ö' => 'o',
            'ü' => 'u',
            'ß' => 's',
            'é' | 'è' | 'ê' => 'e',
            'á' | 'à' | 'â' => 'a',
            c => c,
        })
        .collect()
}

/// A listed state as an id: a number, a numeric string, or an exact state name
/// resolved (and remembered) with `hoi4_states`.
pub(super) fn resolve_state(
    state: &mut State,
    tools: &dyn Tools,
    item: &Value,
) -> std::result::Result<i64, String> {
    if let Some(id) = item.as_i64() {
        return Ok(id);
    }
    let Some(name) = item.as_str() else {
        return Err(format!("{item}:bad_entry"));
    };
    if let Ok(id) = name.trim().parse::<i64>() {
        return Ok(id);
    }
    if let Some(id) = state.con.names.get(&plain(name)) {
        return Ok(*id);
    }
    let found = tools
        .call("hoi4_states", &json!({"query": name}))
        .map_err(|e| format!("{name}:name_lookup_{}", e.code))?;
    let rows = list(&found, "states");
    let wanted = plain(name);
    let hit = rows
        .iter()
        .find(|r| plain(text(&r["name"])) == wanted)
        .or_else(|| (rows.len() == 1).then(|| &rows[0]))
        .and_then(|r| r["state_id"].as_i64());
    match hit {
        Some(id) => {
            state.con.names.insert(wanted, id);
            Ok(id)
        }
        None => Err(format!("{name}:name_not_found")),
    }
}

/// Own states of the player (for the fallback), read at most every 5 game days.
pub(super) fn own_states(
    state: &mut State,
    tools: &dyn Tools,
    tag: &str,
    now: GameHour,
) -> Vec<i64> {
    if let Some((at, ids)) = &state.con.own {
        if now - *at < 5 * DAY {
            return ids.clone();
        }
    }
    // Best places first: fully held, away from any enemy (w24 built in low-infrastructure states
    // and on the front: a state on a hostile border is ranked last and marked `conexposed:<id>`),
    // then the highest infrastructure.
    let front: HashSet<i64> = tools
        .call("hoi4_wars", &json!({}))
        .map(|w| {
            list(&w, "borders")
                .iter()
                .filter(|b| b["hostile"] == json!(true))
                .flat_map(|b| list(b, "own_border_states"))
                .filter_map(|v| v.as_i64())
                .collect()
        })
        .unwrap_or_default();
    let mut rows: Vec<(i64, i64, bool)> = tools
        .call("hoi4_states", &json!({"query": tag}))
        .map(|found| {
            list(&found, "states")
                .iter()
                .filter(|r| {
                    let ok = |k: &str| r[k].as_str().is_none_or(|o| o == tag);
                    ok("owner")
                        && ok("controller")
                        && list(r, "provinces_held_by_others").is_empty()
                })
                .filter_map(|r| {
                    let id = r["state_id"].as_i64()?;
                    // construction speed: the state's infrastructure (the game's bonus per
                    // level), the level the read shows now before its starting level
                    let infra = r["infrastructure"]
                        .as_i64()
                        .or(r["infrastructure_start"].as_i64())
                        .unwrap_or(0);
                    Some((id, infra, front.contains(&id)))
                })
                .collect()
        })
        .unwrap_or_default();
    // exposure first (a state on a hostile border comes after every other one and is used only
    // when nothing else has room), then the fastest building, then the id
    rows.sort_by_key(|(id, infra, exposed)| (*exposed, std::cmp::Reverse(*infra), *id));
    let exposed: Vec<i64> = rows.iter().filter(|r| r.2).map(|r| r.0).collect();
    state.done.retain(|k, _| !k.starts_with("conexposed:"));
    for id in &exposed {
        state.done.insert(format!("conexposed:{id}"), now);
    }
    let ids: Vec<i64> = rows.into_iter().map(|(id, _, _)| id).collect();
    if !ids.is_empty() {
        state.con.own = Some((now, ids.clone()));
    }
    ids
}

/// One construction decision: at most one building order. Sets the tick's
/// digest line (`state.con.digest`) so the player can see why nothing was queued:
/// `construction: idle=N min=M queued=[..] skipped=[state:reason,..] total=K`.
pub(super) fn construction_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    economy: &Value,
) -> Result<Option<String>> {
    // one writer per pool: the core's construction lane owns a queue the plan gives no rows
    if crate::exec_owner_lanes::owned_by_core(plan, "construction") {
        return Ok(None);
    }
    // the construction owner: with no row the queue still gets the best default the targets
    // call for (civilian or military factories, any own state with room)
    let defaults: Vec<Value>;
    let mut jobs = list(plan, "construction");
    if jobs.is_empty() {
        if plan["construction"] == json!(false) {
            return Ok(None);
        }
        let dropped = plan_manage::war_drops_civs(state, tools, plan, now);
        let (made, why) = crate::owners::construction_default(plan, now, dropped);
        plan_manage::note(state, "construction_owner", why);
        defaults = made;
        jobs = &defaults;
    }
    // Spare capacity: the pool minus what queued projects already use (older servers
    // report only the pool).
    let idle = economy["civilian_factories_idle"]
        .as_i64()
        .or(economy["civilian_factories_available_for_projects"].as_i64())
        .unwrap_or(0);
    let min_idle = plan["construction_min_idle"].as_i64().unwrap_or(4);
    let mut skipped: Vec<String> = Vec::new();
    let mut queued: Vec<String> = Vec::new();
    let line = |state: &State, why: &str, queued: &[String], skipped: &[String]| {
        format!(
            "construction: idle={idle} min={min_idle} queued=[{}] skipped=[{}] total={} {why}",
            queued.join(","),
            skipped.join(","),
            state.con.queued_total
        )
    };
    // Keep the queue `construction_queue_depth` projects deep (default 3) so the factories
    // never wait for the next tick when a project finishes; older servers do not report the
    // queue and fall back to idle factories only.
    // At least one project per 15 factories the pool holds (a project takes at most 15) and
    // one more: with three projects 49-65 of 117 civilian factories sat idle in July-August 1939
    // (g17g2, 18 Nov 2026).
    let pool = economy["civilian_factories_available_for_projects"]
        .as_i64()
        .unwrap_or(0)
        .max(0);
    let depth = plan["construction_queue_depth"]
        .as_i64()
        .unwrap_or(3)
        .max((pool + 14) / 15 + 1)
        .clamp(0, 20);
    let in_queue = economy["construction_projects_queued"].as_i64();
    let short = in_queue.map_or(0, |n| (depth - n).max(0));
    if idle < min_idle && short == 0 {
        state.con.digest = Some(line(
            state,
            "(factories busy and the queue is full)",
            &queued,
            &skipped,
        ));
        return Ok(None);
    }
    if state.con.yield_next {
        state.con.yield_next = false;
        state.con.digest = Some(line(
            state,
            "(yielded this tick to armies and war)",
            &queued,
            &skipped,
        ));
        return Ok(None);
    }
    if now < state.con.pause_until {
        state.con.digest = Some(line(
            state,
            "(paused: input was blocked by a pop-up or event)",
            &queued,
            &skipped,
        ));
        return Ok(None);
    }
    let full_days = plan["construction_full_days"]
        .as_i64()
        .unwrap_or(14)
        .clamp(1, 365);
    let probe =
        plan["construction_probe_slots"] != json!(false) && now >= state.con.probe_off_until;
    let fallback_all = plan["construction_fallback_any_own_state"] == json!(true);
    let tag = text(&economy["player"]).to_string();
    // At war no new civilian factories unless the plan keeps them (plan_manage.rs)
    let no_civs = jobs
        .iter()
        .any(|j| text(&j["building"]) == "industrial_complex")
        && plan_manage::war_drops_civs(state, tools, plan, now);

    for (job_index, job) in jobs.iter().enumerate() {
        let building = text(&job["building"]).to_string();
        if building.is_empty() {
            skipped.push(format!("job{job_index}:no_building"));
            continue;
        }
        if no_civs && building == "industrial_complex" {
            skipped.push(format!("job{job_index}:industrial_complex_at_war"));
            continue;
        }
        let want = job["count"].as_i64().unwrap_or(1).clamp(1, 10);
        // listed states first, then (opt-in) every other own state
        let mut ids: Vec<i64> = Vec::new();
        for item in list(job, "states") {
            if state.skipped(now, "conname", &item.to_string()) {
                skipped.push(format!("{}:unresolved", text_or(item)));
                continue;
            }
            match resolve_state(state, tools, item) {
                Ok(id) => {
                    if !ids.contains(&id) {
                        ids.push(id)
                    }
                }
                Err(why) => {
                    state.skip(now, "conname", &item.to_string(), DAY);
                    skipped.push(why);
                }
            }
        }
        let usable = |state: &State, id: i64| {
            !state.done.contains_key(&format!("conmax:{building}:{id}"))
                && !state.skipped(now, "confull", &full_key(&building, id))
                && !state.skipped(now, "con", &format!("{building}:{id}"))
        };
        let mut eligible: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| usable(state, *id))
            .collect();
        let listed = !eligible.is_empty();
        if eligible.is_empty()
            && (fallback_all || job["fallback_any_own_state"] == json!(true))
            && !tag.is_empty()
        {
            for id in own_states(state, tools, &tag, now) {
                if !ids.contains(&id) && usable(state, id) {
                    eligible.push(id);
                }
            }
        }
        for id in &ids {
            if !eligible.contains(id) {
                let why = if state.skipped(now, "confull", &full_key(&building, *id)) {
                    "full"
                } else {
                    "retry_later"
                };
                skipped.push(format!("{id}:{why}"));
            }
        }
        if eligible.is_empty() {
            continue;
        }
        // take turns between the listed states; the fallback keeps its best-first order
        if listed {
            let turn = state.con.rr % eligible.len();
            eligible.rotate_left(turn);
        }
        // read free slots where they are unknown or stale
        if probe && SHARED_SLOT_BUILDINGS.contains(&building.as_str()) {
            let unknown: Vec<i64> = eligible
                .iter()
                .copied()
                .filter(|id| {
                    state
                        .con
                        .free
                        .get(id)
                        .is_none_or(|(_, at)| now - *at >= SLOT_READING_AGE)
                })
                .take(PROBE_BATCH)
                .collect();
            if !unknown.is_empty() {
                match tools.call(
                    "hoi4_state_slots",
                    &json!({"state_ids": unknown, "lease_token": lease}),
                ) {
                    Ok(read) => {
                        for row in list(&read, "states") {
                            let Some(id) = row["state_id"].as_i64() else {
                                continue;
                            };
                            match row["free_slots"].as_u64() {
                                Some(free) => {
                                    state.con.free.insert(id, (free as u32, now));
                                    if free == 0 {
                                        state.skip(
                                            now,
                                            "confull",
                                            &full_key(&building, id),
                                            full_days * DAY,
                                        );
                                    }
                                }
                                None => {
                                    // not an own state, or the view never opened
                                    state.skip(now, "con", &format!("{building}:{id}"), 2 * DAY);
                                    skipped.push(format!("{id}:slots_unreadable"));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if e.code == "action_uncertain" {
                            return Err(e);
                        }
                        // reading slots is optional: add blindly, read again later
                        state.con.probe_off_until = now + DAY;
                        skipped.push(format!("probe:{}", e.code));
                    }
                }
                eligible.retain(|id| usable(state, *id));
            }
            if listed {
                // most free slots first; unknown ones keep their turn order
                eligible.sort_by_key(|id| {
                    std::cmp::Reverse(state.con.free.get(id).map_or(1, |(f, _)| (*f).min(99)))
                });
            } else {
                // the fallback's own ranking (unexposed, fastest) stands; a state with no room
                // goes last (an exposed state is reached only when no other has room)
                eligible.sort_by_key(|id| {
                    (
                        state.done.contains_key(&format!("conexposed:{id}")),
                        state.con.free.get(id).is_some_and(|(f, _)| *f == 0),
                    )
                });
            }
        }
        // a state that took this building in the last week goes after the others: the same
        // count-1 order to the same state twice in a week read as a duplicate action (t1939k,
        // 24 Nov 2026: 8 of 13 duplicate issues were air bases added one level at a time to one
        // state while other listed states took none); the order is stable otherwise
        eligible.sort_by_key(|id| {
            state
                .done
                .get(&format!("conlast:{building}:{id}"))
                .is_some_and(|at| now - *at < 7 * DAY)
        });
        let Some(&id) = eligible.first() else {
            continue;
        };
        let known_free = state.con.free.get(&id).map(|(f, _)| i64::from(*f));
        // Fill idle capacity in one action: each project takes at most 15 civilian
        // factories, so queue about idle/15 + 1 buildings (job count at least, 5 at most).
        // A short queue alone adds one building per line: a line of n buildings still works
        // through them one at a time, so lines (not buildings) keep the factories busy.
        let want = want.max((idle / 15 + 1).min(5));
        let count = want
            .min(state.con.cap.get(&id).copied().unwrap_or(want))
            .min(known_free.unwrap_or(want))
            .max(1);
        let mut args = json!({"building": building, "state_id": id, "count": count});
        // every free slot of the state at once: one Shift+Click (manage.bulk construction_fill)
        if count > 1 && known_free == Some(count) && state.bulk_on("construction_fill") {
            args["fill"] = json!(true);
        }
        let (ok, why) = state.act(tools, lease, "hoi4_construction_add", args, "co")?;
        state.con.rr += 1;
        if !ok && why.starts_with("skipped") {
            // the order rests on its own failure memory and sent no input: it does not take
            // this tick's turn from the jobs after it (live 16 Nov 2026: an infrastructure job
            // in three states the game always refused held the stage while 62 civilian
            // factories stood idle for two months)
            state.skip(now, "con", &format!("{building}:{id}"), 6);
            skipped.push(format!("{id}:resting"));
            continue;
        }
        if ok {
            state.done.insert(format!("conlast:{building}:{id}"), now);
            state.con.full_streak.remove(&full_key(&building, id));
            state.con.fails.remove(&id);
            state.con.queued_total += count as u64;
            state.con.last_queue = Some(now);
            state.con.yield_next = true;
            queued.push(format!("{building}@{id}x{count}"));
            if let Some((free, _)) = state.con.free.get_mut(&id) {
                *free = free.saturating_sub(count as u32);
                if *free == 0 {
                    state.skip(now, "confull", &full_key(&building, id), full_days * DAY);
                }
            }
        } else {
            match refusal(&why) {
                Refusal::Full if count > 1 => {
                    // maybe only some slots were free: take them one at a time
                    state.con.cap.insert(id, 1);
                    skipped.push(format!("{id}:one_at_a_time"));
                }
                Refusal::Full if !SHARED_SLOT_BUILDINGS.contains(&building.as_str()) => {
                    // A level building (infrastructure, air base, radar, ...) refused one more
                    // level: the state is at its maximum with what is built and queued (the
                    // refusals of gr1-gr6 and pm1 read 3 built + 2 queued of 5). It is done for
                    // this job; asking again only repeated the refusal.
                    state.done.insert(format!("conmax:{building}:{id}"), now);
                    skipped.push(format!("{id}:at_max"));
                }
                Refusal::Full => {
                    // a state the game keeps refusing rests twice as long each time, so a job the
                    // game never allows there stops costing the stage its turns
                    let streak = state
                        .con
                        .full_streak
                        .entry(full_key(&building, id))
                        .or_insert(0);
                    let days = (full_days << (*streak).min(5)).min(365);
                    *streak += 1;
                    state.skip(now, "confull", &full_key(&building, id), days * DAY);
                    state.con.free.insert(id, (0, now));
                    skipped.push(format!("{id}:full"));
                }
                Refusal::Partial => {
                    state.con.cap.insert(id, 1);
                    state.con.last_queue = Some(now);
                    state.con.free.remove(&id);
                    skipped.push(format!("{id}:partial"));
                }
                Refusal::Blocked => {
                    state.con.pause_until = now + 6;
                    skipped.push(format!("{id}:blocked"));
                }
                Refusal::Transient => {
                    let fails = state.con.fails.entry(id).or_insert(0);
                    *fails += 1;
                    let hours = if *fails >= 3 { 2 * DAY } else { 6 };
                    if *fails >= 3 {
                        *fails = 0;
                    }
                    state.skip(now, "con", &format!("{building}:{id}"), hours);
                    skipped.push(format!("{id}:retry_later"));
                }
            }
        }
        let note = format!("{ok} {why}");
        state.con.digest = Some(line(state, &note, &queued, &skipped));
        return Ok(Some(format!(
            "construct {building} {id}: {ok} {why} x{count}"
        )));
    }
    let why = if jobs.iter().all(|j| list(j, "states").is_empty()) {
        "(no states listed)"
    } else {
        "(every listed state is full, unresolved or waiting to retry)"
    };
    state.con.digest = Some(line(state, why, &queued, &skipped));
    Ok(None)
}

#[cfg(test)]
mod owner_lane_tests {
    use super::*;
    use std::cell::RefCell;

    struct Game {
        calls: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push((name.into(), args.clone()));
            if args.get("request_id").is_some() {
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(match name {
                // state 3 borders an enemy at war with us
                "hoi4_wars" => json!({"borders": [{"hostile": true, "own_border_states": [3]}]}),
                "hoi4_states" => json!({"states": [
                    {"state_id": 1, "owner": "ZZA", "controller": "ZZA", "infrastructure": 2},
                    {"state_id": 2, "owner": "ZZA", "controller": "ZZA", "infrastructure": 5},
                    {"state_id": 3, "owner": "ZZA", "controller": "ZZA", "infrastructure": 9}]}),
                "hoi4_state_slots" => json!({"states": [
                    {"state_id": 1, "free_slots": 3}, {"state_id": 2, "free_slots": 0},
                    {"state_id": 3, "free_slots": 5}]}),
                _ => json!({}),
            })
        }
    }
    fn adds(g: &Game) -> Vec<(String, i64)> {
        g.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_construction_add" && a.get("request_id").is_some())
            .map(|(_, a)| {
                (
                    a["building"].as_str().unwrap_or("").to_string(),
                    a["state_id"].as_i64().unwrap_or(0),
                )
            })
            .collect()
    }
    fn economy() -> Value {
        json!({"player": "ZZA", "civilian_factories_idle": 30,
               "civilian_factories_available_for_projects": 30, "construction_projects_queued": 0})
    }
    const NOW: GameHour = 60_787_800;

    #[test]
    fn with_no_rows_the_queue_is_filled_in_the_fastest_unexposed_state_with_room() {
        let g = Game {
            calls: RefCell::new(Vec::new()),
        };
        let mut state = State::default();
        construction_step(&mut state, &g, &json!({}), "l", NOW, &economy()).unwrap();
        // state 2 builds faster but has no room; state 3 is fastest but on a hostile border
        assert_eq!(adds(&g), vec![("industrial_complex".to_string(), 1)]);
        let why = plan_manage::note_of(&state, "construction_owner").unwrap_or("");
        assert!(why.contains("no construction row"), "{why}");
    }

    #[test]
    fn rows_present_or_construction_false_keep_the_fallback_silent() {
        let g = Game {
            calls: RefCell::new(Vec::new()),
        };
        let plan =
            json!({"construction": [{"building": "arms_factory", "states": [1], "count": 1}]});
        construction_step(&mut State::default(), &g, &plan, "l", NOW, &economy()).unwrap();
        assert!(
            adds(&g).iter().all(|(b, _)| b == "arms_factory"),
            "{:?}",
            adds(&g)
        );
        let g = Game {
            calls: RefCell::new(Vec::new()),
        };
        let out = construction_step(
            &mut State::default(),
            &g,
            &json!({"construction": false}),
            "l",
            NOW,
            &economy(),
        )
        .unwrap();
        assert_eq!(out, None);
        assert!(adds(&g).is_empty());
    }
}
