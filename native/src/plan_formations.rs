//! Concentrated command: formations, the tasks inside them, their commanders and the theatre's
//! army group. A child module of `plan_run` (declared there with `#[path]`) like plan_military.rs.
//!
//! The principle: commanders gain experience and traits from the battles of the divisions they
//! lead, and a field marshal from the armies of his group. Command is therefore concentrated in a
//! few standing formations that fight, each led by a general who keeps it, all under one field
//! marshal per theatre. A guard post, a corridor hold or a border watch is a task given to
//! divisions inside such a formation (its front line covers the state), never an army of its
//! own: an army of one or two divisions gives its general almost nothing to learn from, leaves
//! commanders idle, and its small neighbourhood makes the pocket rule fire on every enemy move.
//!
//! [`concentrate`] rewrites the plan for the tick (the plan file is never changed):
//!   - an `army_layout` entry with `task_of` is a task of that formation: no army is made for it,
//!     its states join the formation's `covers`, and anything that named it (hold_targets,
//!     vp_targets, army_group) names the formation;
//!   - an entry below `armies.min_divisions` (default 3) without a named general is a task of the
//!     formation of its state (strike first), else of the first formation;
//!   - at most `armies.max_per_group` formations (default 3) per theatre: strike roles first,
//!     then roles with a named general, in plan order; the rest become tasks the same way.
//!     A theatre is the whole layout when the plan has at most one army group, else each group;
//!   - one army group over the theatre's formations: the plan's single group is widened to every
//!     formation, a plan without one gets `ag_theatre` (marshal: the best free field marshal);
//!   - `armies.concentrate: false` keeps the plan as written, and so does a defender's hold
//!     (`war.posture` "defend", no axes): its guard posts stay armies of their own.
//!
//! [`command_step`] then brings the game in line, one verified action at a time:
//!   1. an army bound to a task, and any other army standing in the theatre that no formation
//!      plays, is merged into its formation (hoi4_army_merge; never above `armies.max`, 24): the
//!      task's formation, else the one whose region holds the army's state, then the nearest
//!      with room; one with room for only part of it is filled to strength (hoi4_army_detach
//!      `into`) and the rest go to the next;
//!   2. every army with at least `armies.min_for_general` divisions (default 1) gets a general
//!      once: the layout's general, then `armies.generals`, then the best free commander of the
//!      country for its role (attack and planning for strike formations, defence otherwise;
//!      marshal candidates and field-marshal traits are kept for the army group). A commander
//!      is never moved from another army (no reassignment: assigning resets his bonuses);
//!   3. the army groups (plan_military.rs `army_group_step`).
use super::{ints, list, plan_military, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Default cap of formations under one field marshal.
const MAX_PER_GROUP: usize = 3;
/// Default smallest formation: an entry below it without a named general is a task.
const MIN_DIVISIONS: u64 = 3;

/// Traits that mark a field marshal (kept for the army group when generals are picked).
pub(super) const MARSHAL_TRAITS: [&str; 9] = [
    "offensive_doctrine",
    "defensive_doctrine",
    "logistics_wizard",
    "thorough_planner",
    "fast_planner",
    "inflexible_strategist",
    "organisational_leader",
    "aggressive_assaulter",
    "charismatic",
];

fn push_unique(target: &mut Value, key: &str, ids: &[i64]) {
    let mut have = ints(&target[key]);
    for id in ids {
        if !have.contains(id) {
            have.push(*id);
        }
    }
    if !have.is_empty() {
        target[key] = json!(have);
    }
}

/// The plan for this tick with command concentrated (see the module text); None when nothing
/// changes.
pub(super) fn concentrate(plan: &Value) -> Option<Value> {
    let cfg = &plan["armies"];
    if cfg["concentrate"] == json!(false) {
        return None;
    }
    // A defender's guard posts stand where they are: folded into a formation they went with it
    // when it marched to its own post (Gondar's two divisions and Addis
    // Ababa's one became part of the Army of Hararghe, which marched south-east; Italy walked
    // through the empty west to the capital by 28 March). Concentration resumes with the
    // counter-attack phase.
    if plan["war"]["posture"] == json!("defend")
        && plan["war"]["axes"].as_array().is_none_or(|a| a.is_empty())
    {
        return None;
    }
    let layout = plan["army_layout"].as_array()?;
    let max_per_group = cfg["max_per_group"]
        .as_u64()
        .map_or(MAX_PER_GROUP, |n| n as usize);
    let min_divisions = cfg["min_divisions"].as_u64().unwrap_or(MIN_DIVISIONS);
    let hints: Vec<String> = layout
        .iter()
        .map(|e| text(&e["name_hint"]).to_string())
        .collect();
    let groups = list(plan, "army_group");
    // theatre of each entry: its group's index when the plan has several groups, else 0
    let theatre_of = |hint: &str| -> usize {
        if groups.len() < 2 {
            return 0;
        }
        groups
            .iter()
            .position(|g| strings(g, "armies").iter().any(|a| a == hint))
            .map_or(usize::MAX, |i| i + 1)
    };
    let strike = |i: usize| text(&layout[i]["role"]) == "strike";
    let general = |i: usize| !text(&layout[i]["general"]).trim().is_empty();
    // formations before the cap: no task_of, big enough or with a general
    let mut candidates: Vec<usize> = (0..layout.len())
        .filter(|&i| !hints[i].is_empty())
        .filter(|&i| text(&layout[i]["task_of"]).is_empty())
        .filter(|&i| layout[i]["count"].as_u64().unwrap_or(1) >= min_divisions || general(i))
        .collect();
    candidates.sort_by_key(|&i| (!strike(i), !general(i), i));
    let mut kept: Vec<usize> = Vec::new();
    let mut per: HashMap<usize, usize> = HashMap::new();
    for i in candidates {
        let t = theatre_of(&hints[i]);
        let n = per.entry(t).or_default();
        if max_per_group == 0 || t == usize::MAX || *n < max_per_group {
            *n += 1;
            kept.push(i);
        }
    }
    if kept.is_empty() {
        return None;
    }
    kept.sort_unstable();
    let kept_hints: Vec<String> = kept.iter().map(|&i| hints[i].clone()).collect();
    // the formation each other entry is a task of
    let mut tasks: BTreeMap<String, String> = BTreeMap::new();
    let mut far: Vec<String> = Vec::new();
    for i in 0..layout.len() {
        if hints[i].is_empty() || kept.contains(&i) {
            continue;
        }
        let e = &layout[i];
        let named = text(&e["task_of"]);
        let home = e["state"].as_i64();
        let t = theatre_of(&hints[i]);
        let same_theatre: Vec<usize> = kept
            .iter()
            .copied()
            .filter(|&k| groups.len() < 2 || theatre_of(&hints[k]) == t)
            .collect();
        let pool = if same_theatre.is_empty() {
            kept.clone()
        } else {
            same_theatre
        };
        let covers_home = |k: usize| {
            let f = &layout[k];
            home.is_some_and(|h| {
                f["state"].as_i64() == Some(h)
                    || ints(&f["axis"]).contains(&h)
                    || ints(&f["covers"]).contains(&h)
                    || ints(&f["guard_states_in_order"]).contains(&h)
            })
        };
        let by_name = kept.iter().copied().find(|&k| hints[k] == named);
        let placed = by_name
            .or_else(|| {
                pool.iter()
                    .copied()
                    .filter(|&k| layout[k]["state"].as_i64() == home)
                    .min_by_key(|&k| (!strike(k), k))
            })
            .or_else(|| pool.iter().copied().find(|&k| covers_home(k)));
        // no formation works in its state: the plan's references go to the first one, and its
        // army joins the nearest formation on the map (command_step knows the state positions)
        if placed.is_none() {
            far.push(hints[i].clone());
        }
        tasks.insert(hints[i].clone(), hints[placed.unwrap_or(pool[0])].clone());
    }
    // a task named as task_of of another task resolves to that task's formation
    let resolve = |h: &str| -> String { tasks.get(h).cloned().unwrap_or_else(|| h.to_string()) };
    let mut out = plan.clone();
    let mut new_layout: Vec<Value> = kept.iter().map(|&i| layout[i].clone()).collect();
    for (task, formation) in &tasks {
        if far.contains(task) {
            continue;
        }
        let Some(e) = layout.iter().find(|e| text(&e["name_hint"]) == task) else {
            continue;
        };
        let Some(f) = new_layout
            .iter_mut()
            .find(|f| text(&f["name_hint"]) == formation)
        else {
            continue;
        };
        let mut covered: Vec<i64> = e["state"].as_i64().into_iter().collect();
        covered.extend(ints(&e["guard_states_in_order"]));
        covered.extend(ints(&e["covers"]));
        push_unique(f, "covers", &covered);
        push_unique(f, "axis", &ints(&e["axis"]));
        // the task's size is what the formation keeps on those states (plan_strike.rs posts)
        if let Some(count) = e["count"].as_u64().filter(|c| *c > 0) {
            if !f["cover_counts"].is_object() {
                f["cover_counts"] = json!({});
            }
            for s in &covered {
                let key = s.to_string();
                let have = f["cover_counts"][&key].as_u64().unwrap_or(0);
                f["cover_counts"][&key] = json!(have.max(count));
            }
        }
    }
    // already concentrated and nothing to widen: leave the plan alone
    let one_theatre = groups.len() < 2;
    let group_ok = !one_theatre
        || (groups.len() == 1 && {
            let have = strings(&groups[0], "armies");
            kept_hints.iter().all(|h| have.contains(h))
                && have.iter().all(|h| !tasks.contains_key(h))
        })
        || (groups.is_empty() && kept_hints.len() < 2);
    if tasks.is_empty() && group_ok {
        return None;
    }
    out["army_layout"] = json!(new_layout);
    // anything that named a task names its formation; a hold of a task is the formation's front
    if let Some(holds) = out["hold_targets"].as_array_mut() {
        for h in holds {
            let army = text(&h["army"]).to_string();
            if let Some(f) = tasks.get(&army) {
                h["task_of"] = json!(f);
                if let Some(o) = h.as_object_mut() {
                    o.remove("army");
                }
            }
        }
    }
    if let Some(vps) = out["vp_targets"].as_array_mut() {
        for v in vps {
            let army = text(&v["army"]).to_string();
            if tasks.contains_key(&army) {
                v["army"] = json!(resolve(&army));
            }
        }
    }
    let mut new_groups: Vec<Value> = groups.to_vec();
    for g in &mut new_groups {
        let mut armies: Vec<String> = Vec::new();
        for a in strings(g, "armies") {
            let a = resolve(&a);
            if !armies.contains(&a) {
                armies.push(a);
            }
        }
        g["armies"] = json!(armies);
    }
    if one_theatre && kept_hints.len() >= 2 {
        if new_groups.is_empty() {
            new_groups.push(json!({"id": "ag_theatre", "name": "theatre", "armies": kept_hints}));
        } else {
            let mut armies = strings(&new_groups[0], "armies");
            for h in &kept_hints {
                if !armies.contains(h) {
                    armies.push(h.clone());
                }
            }
            new_groups[0]["armies"] = json!(armies);
        }
    }
    new_groups.retain(|g| list(g, "armies").len() >= 2);
    out["army_group"] = json!(new_groups);
    out["_formations"] = json!({"formations": kept_hints, "tasks": tasks, "nearest": far});
    Some(out)
}

/// Every state a formation works in: its home, axis, covers and guard posts (and its tasks').
fn theatre_states(plan: &Value) -> HashSet<i64> {
    let mut out: HashSet<i64> = HashSet::new();
    for e in list(plan, "army_layout") {
        out.extend(e["state"].as_i64());
        for key in ["axis", "covers", "guard_states_in_order"] {
            out.extend(ints(&e[key]));
        }
    }
    out.extend(ints(&plan["armies"]["states"]));
    out.extend(ints(&plan["war"]["theatre"]));
    out
}

/// The country tag commanders must belong to (their character ids start with it).
fn own_tag(state: &State, tools: &dyn Tools, plan: &Value) -> String {
    if let Some(t) = plan["war"]["me"].as_str() {
        return t.to_string();
    }
    if let Some(t) = state
        .persist
        .identity
        .as_ref()
        .and_then(|i| i["player"].as_str())
    {
        return t.to_string();
    }
    tools
        .call("hoi4_overview", &json!({}))
        .ok()
        .and_then(|v| v["player"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// A commander row is one of ours, free and not marked unassignable. A `stale` row (read while
/// the commander list was closed) is still a candidate: the commander tool opens the list itself
/// and refuses a name it does not offer, and who leads an army is read from the armies, not from
/// the list (pm6: with the list closed every free general read stale, so armies
/// whose planned general was hidden stayed without any general).
fn free_own(c: &Value, tag: &str) -> bool {
    let id = text(&c["id"]);
    (tag.is_empty() || id.is_empty() || id.starts_with(&format!("{tag}_")))
        && c["assigned_to"].is_null()
        && c["available"] != json!(false)
}

/// The free commanders of the country that can be picked. The country's leader list also holds
/// characters who are not generals now (advisers, leaders a later focus recruits); the game's
/// commander list never offers those. Once the roster has seen that list (a row says
/// `listed_in_panel_or_assigned`), only the rows it showed are candidates; a roster that has not
/// seen it yet offers every free row.
fn pickable<'a>(rows: &'a [Value], tag: &str) -> Vec<&'a Value> {
    let free: Vec<&Value> = rows.iter().filter(|c| free_own(c, tag)).collect();
    let seen = rows
        .iter()
        .any(|c| c["listed_in_panel_or_assigned"] == json!(true) && c["assigned_to"].is_null());
    if !seen {
        return free;
    }
    free.into_iter()
        .filter(|c| c["listed_in_panel_or_assigned"] != json!(false))
        .collect()
}

/// Whether a commander row's army role is visible now: the roster's `visible_when` (the game's
/// own `visible` trigger of the role, common/characters) holds. A leader the game hides stays in
/// the country's leader list and an assignment by command reads back verified, then the game
/// takes him off the army: Armee Pommern got eight generals in 150 days, Hoth, Rommel,
/// Manteuffel, Student, Hausser, Dietrich and Hell all hidden until a focus (g92b).
/// Only a trigger that holds counts: an unreadable one (a global flag) keeps the leader out.
pub(super) fn role_visible(
    state: &mut State,
    tools: &dyn Tools,
    row: &Value,
    now: GameHour,
) -> bool {
    match &row["visible_when"] {
        Value::Null => true,
        when => super::judge(state, tools, when, now) == crate::plan_predicate::Truth::True,
    }
}

/// The names of the rows whose army role the game hides now ([`role_visible`]).
pub(super) fn hidden_now(
    state: &mut State,
    tools: &dyn Tools,
    rows: &[Value],
    now: GameHour,
) -> HashSet<String> {
    rows.iter()
        .filter(|c| !c["visible_when"].is_null() && c["assigned_to"].is_null())
        .filter(|c| !role_visible(state, tools, c, now))
        .map(|c| text(&c["name"]).to_string())
        .collect()
}

fn num(c: &Value, key: &str) -> i64 {
    c[key].as_i64().unwrap_or(0)
}

fn has_marshal_trait(c: &Value) -> bool {
    strings(c, "traits")
        .iter()
        .any(|t| MARSHAL_TRAITS.contains(&t.as_str()))
}

/// Score of a general for a formation's role.
fn general_score(c: &Value, strike: bool) -> i64 {
    let traits = strings(c, "traits");
    let fit: i64 = traits
        .iter()
        .map(|t| match t.as_str() {
            "infantry_officer" | "trait_mountaineer" | "desert_fox" | "hill_fighter"
            | "armor_officer" | "panzer_leader" | "trait_engineer" | "fortress_buster"
                if strike =>
            {
                2
            }
            "unyielding_defender" | "trait_cautious" | "organizer" | "trait_engineer"
                if !strike =>
            {
                2
            }
            _ => 0,
        })
        .sum();
    let (main, second) = if strike {
        (num(c, "attack"), num(c, "planning"))
    } else {
        (num(c, "defense"), num(c, "logistics"))
    };
    num(c, "skill") * 10 + main * 3 + second * 2 + fit - if has_marshal_trait(c) { 6 } else { 0 }
}

/// Whether a commander row is a field marshal already: the commander list showed his row
/// without the Promote button (the button is drawn only for a general a group would need
/// promoted). A row the list has not shown is not known to be one.
pub(super) fn is_field_marshal(c: &Value) -> bool {
    c["rank"] == json!("field_marshal")
        || (c["listed_in_panel_or_assigned"] == json!(true)
            && c["promotion_needed_for_group"] == json!(false))
}

/// The best free field marshal of the country, outside `skip`: a field marshal the country
/// already has before any general who would have to be promoted (value judgement: promotion
/// costs PROMOTE_LEADER_CP_COST command power, game fact 40 in 1.19, while a field marshal
/// left unassigned earns nothing; owner: Germany starts with enough field
/// marshals), then field-marshal traits, skill and planning plus logistics.
pub(super) fn best_marshal(
    state: &State,
    tools: &dyn Tools,
    plan: &Value,
    skip: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let tag = own_tag(state, tools, plan);
    let read = tools.call("hoi4_commanders", &json!({})).ok()?;
    best_marshal_of(list(&read, "commanders"), &tag, skip)
}

/// [`best_marshal`] over a commander read; pure.
pub(super) fn best_marshal_of(
    rows: &[Value],
    tag: &str,
    skip: &dyn Fn(&str) -> bool,
) -> Option<String> {
    pickable(rows, tag)
        .into_iter()
        .filter(|c| !skip(text(&c["name"])))
        // a leader whose role the game hides until a trigger is no fallback: the plan names him
        // when his focus is due (the fill reads his trigger, see `role_visible`)
        .filter(|c| c["visible_when"].is_null())
        .max_by_key(|c| {
            (
                is_field_marshal(c),
                has_marshal_trait(c),
                num(c, "skill"),
                num(c, "planning") + num(c, "logistics"),
            )
        })
        .map(|c| text(&c["name"]).to_string())
        .filter(|n| !n.is_empty())
}

/// The free commanders of the country (own, leading nothing, offered by the list); pure.
pub(super) fn free_commanders<'a>(rows: &'a [Value], tag: &str) -> Vec<&'a Value> {
    pickable(rows, tag)
}

/// The country tag commanders must belong to.
pub(super) fn country_tag(state: &State, tools: &dyn Tools, plan: &Value) -> String {
    own_tag(state, tools, plan)
}

/// One action at most: merges into formations, generals, army groups (see the module text).
pub(super) fn command_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // (only while an operation runs: a war the war step manages directly gives idle armies
    // their jobs itself)
    if super::plan_operation::active(state)
        && !state.skipped(now, "command", "stragglers")
        && !super::plan_strike::owns_armies(state, plan)
    {
        state.skip(now, "command", "stragglers", DAY / 4);
        if let Some(done) = straggler_step(state, tools, plan, lease, now)? {
            return Ok(Some(done));
        }
    }
    // The merges follow the plan's layout; a general for every army that has none is standing
    // work of every plan (g92a: Armee Pommern without a general for 147 days while
    // free generals were listed). Armies on objective strikes keep their divisions (no merge),
    // not their vacancies.
    if !state.skipped(now, "command", "armies") {
        if let Some(done) = merge_and_lead(state, tools, plan, lease, now)? {
            return Ok(Some(done));
        }
    }
    if let Some(done) = upgrade_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    if let Some(done) = plan_military::army_group_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    plan_military::group_marshal_step(state, tools, plan, lease, now)
}

/// THE STANDING COMMANDER WORK OF EVERY PLAN (divisions without generals
/// in the test wars). A war-first plan had its commander work only inside the war block, which
/// runs while an operation prepares or executes: a 1936 chain created 8 armies and 2 groups in
/// peace and sent no commander order in three and a half years (the block ran once, in August
/// 1939, and was cut at its command step). This step is in every tick pass: a general for every
/// army without one ([`lead_armies`]), a field marshal for every group without one
/// ([`plan_military::group_marshal_step`]), never a move of a leader who leads (no churn, so no
/// change in combat). A formation that newly reads without a commander is answered in the same
/// pass (its rests are lifted once, when it is first seen so), and once a game day the step
/// writes the `command_day` row: every formation still without a commander, with its reason.
pub(super) fn leaders_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        return Ok(None);
    };
    let unled = unled_formations(&roster);
    // a formation first seen without a commander lifts the rests that would make it wait
    for (name, _, _) in &unled {
        if let std::collections::hash_map::Entry::Vacant(e) =
            state.done.entry(format!("cunled:{name}"))
        {
            e.insert(now);
            state.unskip("command", "armies");
            state.unskip("gfm", "x");
            state.unskip("cgen", name);
            state.unskip("gfmg", name);
        }
    }
    let names: HashSet<&str> = unled.iter().map(|(n, _, _)| n.as_str()).collect();
    state
        .done
        .retain(|k, _| k.strip_prefix("cunled:").is_none_or(|n| names.contains(n)));
    let armies = list(&roster, "armies").to_vec();
    if !state.skipped(now, "command", "armies") {
        if let Some(done) = lead_armies(state, tools, plan, lease, now, &armies)? {
            return Ok(Some(done));
        }
    }
    if let Some(done) = plan_military::group_marshal_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    if !state.skipped(now, "command", "day_row") {
        state.skip(now, "command", "day_row", DAY);
        let row = command_day_row(state, plan, &roster, now);
        eprintln!("[command_day] {row}");
        crate::watch::feed().note("command_day", row["without_commander"] != json!(0), row);
    }
    Ok(None)
}

/// The formations that read without a commander: (name, "army" or "army_group", divisions).
/// A group counts by its armies' divisions (an empty group or army needs no leader). Pure.
fn unled_formations(roster: &Value) -> Vec<(String, &'static str, u64)> {
    let groups: HashSet<&str> = list(roster, "army_groups")
        .iter()
        .map(|g| text(&g["army_group"]))
        .collect();
    list(roster, "armies")
        .iter()
        .filter(|a| !groups.contains(text(&a["army"])))
        .filter(|a| text(&a["commander"]).trim().is_empty())
        .filter_map(|a| {
            let n = a["division_count"].as_u64().unwrap_or(0);
            (n > 0).then(|| (text(&a["army"]).to_string(), "army", n))
        })
        .chain(
            plan_military::groups_without_marshal(roster)
                .into_iter()
                .map(|(g, n)| (g, "army_group", n)),
        )
        .collect()
}

/// The names of the formations that read without a commander (the cadence's wake fact). Pure.
pub(super) fn unled_names(roster: &Value) -> std::collections::BTreeSet<String> {
    unled_formations(roster)
        .into_iter()
        .map(|(n, _, _)| n)
        .collect()
}

/// The day's row of the formations without a commander, each with its reason (decision inputs:
/// divisions, the plan's general floor, the rests and stops this lane keeps). Pure on its reads.
fn command_day_row(state: &State, plan: &Value, roster: &Value, now: GameHour) -> Value {
    let min_general = plan["armies"]["min_for_general"]
        .as_u64()
        .unwrap_or(1)
        .max(1);
    let rows: Vec<Value> = unled_formations(roster)
        .into_iter()
        .map(|(name, kind, n)| {
            let why = if kind == "army" && n < min_general {
                format!("{n} division(s), under the plan's general floor of {min_general}")
            } else if state.done.contains_key(&format!("cgenstop:{name}")) {
                "fills did not hold: stopped".to_string()
            } else if state.skipped(now, "cgen", &name) || state.skipped(now, "gfmg", &name) {
                "rests after a refusal or with no free leader (the lane note names which)"
                    .to_string()
            } else {
                "pending: the next pass of this lane".to_string()
            };
            json!({"name": name, "kind": kind, "divisions": n, "reason": why})
        })
        .collect();
    json!({"kind": "command_day", "hour": now, "without_commander": rows.len(),
        "formations": rows, "armies_read": list(roster, "armies").len(),
        "groups_read": list(roster, "army_groups").len()})
}

/// The traits that suit a formation: armour leaders for an armoured formation, attackers for a
/// strike, defenders for a guard (the same families [`general_score`] weighs).
fn role_traits(strike: bool, armour: bool) -> &'static [&'static str] {
    if armour {
        &["armor_officer", "panzer_leader", "panzer_expert"]
    } else if strike {
        &[
            "infantry_officer",
            "trait_mountaineer",
            "desert_fox",
            "hill_fighter",
            "trait_engineer",
            "fortress_buster",
        ]
    } else {
        &[
            "unyielding_defender",
            "trait_cautious",
            "organizer",
            "trait_engineer",
        ]
    }
}

/// Whether a layout entry's formation is armoured: one of its templates is a plan template of
/// role armour, or has an armour battalion. Pure.
fn armoured(plan: &Value, entry: &Value) -> bool {
    let names = strings(entry, "templates");
    list(plan, "templates").iter().any(|t| {
        names.iter().any(|n| n == text(&t["name"]))
            && (text(&t["role"]) == "armour"
                || t["regiments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|col| col.as_array().into_iter().flatten())
                    .any(|r| r.as_str().is_some_and(|r| r.contains("armor"))))
    })
}

/// A commander's standing for a formation: (skill, the formation's traits he has). None while
/// his skill is unknown. Pure.
fn standing(c: &Value, strike: bool, armour: bool) -> Option<(i64, usize)> {
    let skill = c["skill"].as_i64()?;
    let fit = strings(c, "traits")
        .iter()
        .filter(|t| role_traits(strike, armour).contains(&t.as_str()))
        .count();
    Some((skill, fit))
}

/// Whether `cand` is a stronger leader for the formation than `cur`: a higher skill, or the same
/// skill and more of the formation's own traits. Pure.
pub(super) fn stronger(cand: &Value, cur: &Value, strike: bool, armour: bool) -> bool {
    match (
        standing(cand, strike, armour),
        standing(cur, strike, armour),
    ) {
        (Some(a), Some(b)) => a.0 > b.0 || (a.0 == b.0 && a.1 > b.1),
        _ => false,
    }
}

/// (A7; pr193b 1938.09-1939.03: Panzergruppe Ost led by Weichs, a cavalry officer,
/// while Guderian, skill 4 with armor_officer and panzer_leader, led nothing for six months; the
/// fill step gives a general only where an army has none). In peace, a formation of the plan's
/// layout whose general is weaker than a free, visible, suitable one gets that general, ONCE per
/// formation in the run (never churned): the new general is kept there, the plan's own named
/// general on his formation is never replaced, field marshals and the plan's marshals stay for the
/// army groups, an operation's armies are left alone, and the new general's own command limit is
/// the game's (the assignment refuses one above it). At most one change a call, looked at weekly.
fn upgrade_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "army_layout");
    if entries.is_empty() || state.war_active || state.skipped(now, "command", "upgrade") {
        return Ok(None);
    }
    state.skip(now, "command", "upgrade", 7 * DAY);
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let armies = list(&roster, "armies");
    let read = tools.call("hoi4_commanders", &json!({}))?;
    let rows = list(&read, "commanders");
    let tag = own_tag(state, tools, plan);
    let hidden = hidden_now(state, tools, rows, now);
    let marshals: HashSet<String> = list(plan, "army_group")
        .iter()
        .flat_map(|g| match &g["marshal"] {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    let busy: HashSet<String> = armies
        .iter()
        .filter_map(|a| a["commander"].as_str().map(str::to_string))
        .chain(
            rows.iter()
                .filter(|c| !c["assigned_to"].is_null())
                .map(|c| text(&c["name"]).to_string()),
        )
        .collect();
    // the plan's named general of a formation that stands now goes to it by the layout step
    let named_now: HashSet<String> = entries
        .iter()
        .filter(|e| {
            state
                .layout
                .get(text(&e["name_hint"]))
                .is_some_and(|a| armies.iter().any(|x| text(&x["army"]) == a.as_str()))
        })
        .map(|e| text(&e["general"]).to_string())
        .filter(|g| !g.is_empty())
        .collect();
    let row_of = |name: &str| rows.iter().find(|c| text(&c["name"]) == name);
    for e in entries {
        let hint = text(&e["name_hint"]);
        let Some(army) = state.layout.get(hint).filter(|a| !a.is_empty()).cloned() else {
            continue;
        };
        let Some(current) = armies
            .iter()
            .find(|a| text(&a["army"]) == army)
            .and_then(|a| a["commander"].as_str())
            .map(str::to_string)
        else {
            continue;
        };
        if current == text(&e["general"])
            || state.op_owned.contains_key(&army)
            || state.done.contains_key(&format!("cgenup:{army}"))
            || state.done.contains_key(&format!("cgenkeep:{current}"))
            || state.skipped(now, "cgenup", &army)
        {
            continue;
        }
        let Some(cur) = row_of(&current) else {
            continue;
        };
        let strike = text(&e["role"]) != "guard";
        let armour = armoured(plan, e);
        let best = pickable(rows, &tag)
            .into_iter()
            .filter(|c| {
                let n = text(&c["name"]);
                !n.is_empty()
                    && !busy.contains(n)
                    && !hidden.contains(n)
                    && !marshals.contains(n)
                    && !named_now.contains(n)
                    && !is_field_marshal(c)
                    && !state.skipped(now, "cgenx", n)
            })
            .filter(|c| stronger(c, cur, strike, armour))
            .max_by_key(|c| standing(c, strike, armour));
        let Some(best) = best else {
            continue;
        };
        let general = text(&best["name"]).to_string();
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": army, "general": general}),
            "cu",
        )?;
        if ok {
            state.done.insert(format!("cgenup:{army}"), now);
            state.done.insert(format!("cgenkeep:{general}"), now);
        } else {
            state.skip(now, "cgenup", &army, 30 * DAY);
            state.skip(now, "cgenx", &general, 30 * DAY);
        }
        let (a, b) = (
            standing(best, strike, armour).unwrap_or_default(),
            standing(cur, strike, armour).unwrap_or_default(),
        );
        let line = format!(
            "command: {general} (skill {}, {} of the formation's traits) takes {army} from {current} (skill {}, {}), once: {ok} {why}",
            a.0, a.1, b.0, b.1
        );
        plan_military::set_note(state, "command_upgrade", line.clone());
        return Ok(Some(line));
    }
    Ok(None)
}

/// An army with no order at all that no operation names (formation, hold or reserve row) is a
/// straggler while an operation runs: it joins the nearest LINE army of an operation (a formation
/// of role `line` or `wing`) with room (hoi4_army_merge), so no division waits a war out and no new
/// front is drawn (w46e1/f1, w47p1/p2: Mitte Brandenburg and Army 1 stood with no
/// order for the whole war; the plan's `armies.concentrate: false` kept the formation merges
/// off). Never into the armour: infantry in a Panzergruppe slows it (the reason the plan turned
/// concentration off); an armoured straggler in a line army still fights. An army inside an army
/// group (its group's front is its order) is not a straggler.
fn straggler_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let armies = list(&roster, "armies");
    let max = plan["armies"]["max"].as_u64().unwrap_or(24);
    let mut reserved: HashSet<String> = strings(&plan["war"], "reserve").into_iter().collect();
    for op in list(plan, "operations") {
        for r in list(op, "reserve") {
            reserved.insert(text(&r["army"]).to_string());
        }
    }
    let named = |name: &str, state: &State| {
        let hint = state
            .layout
            .iter()
            .find(|(_, a)| a.as_str() == name)
            .map(|(h, _)| h.clone());
        super::plan_operation::names_army(plan, name)
            || hint.is_some_and(|h| {
                super::plan_operation::names_army(plan, &h) || reserved.contains(&h)
            })
            || reserved.contains(name)
    };
    let orderless = |a: &Value| {
        a["battle_plan_orders"].as_u64().unwrap_or(0) == 0
            && a["defensive_orders"].as_u64().unwrap_or(0) == 0
            && a["plan_executing"] != json!(true)
            && a["army_group"].as_str().is_none_or(str::is_empty)
    };
    // the operations' line armies (by army name, a layout hint resolved to its army)
    let lines: HashSet<String> = list(plan, "operations")
        .iter()
        .flat_map(|op| list(op, "formations").iter())
        .filter(|f| matches!(text(&f["role"]), "line" | "wing"))
        .map(|f| {
            let hint = text(&f["army"]);
            state
                .layout
                .get(hint)
                .cloned()
                .unwrap_or_else(|| hint.to_string())
        })
        .collect();
    let sailing = super::plan_ship::claimed(state);
    for a in armies {
        let name = text(&a["army"]).to_string();
        let n = a["division_count"].as_u64().unwrap_or(0);
        if n == 0
            || !orderless(a)
            || state.op_owned.contains_key(&name)
            || named(&name, state)
            || plan_military::invading(state, plan, &name)
            || state.skipped(now, "cmerge", &name)
            || list(a, "divisions")
                .iter()
                .any(|d| d.as_str().is_some_and(|id| sailing.contains(id)))
        {
            continue;
        }
        let here = a["main_state"]
            .as_i64()
            .and_then(|s| state.centers.get(&(s as i32)).copied());
        let target = armies
            .iter()
            .filter(|t| {
                let tn = text(&t["army"]);
                tn != name
                    && lines.contains(tn)
                    && !state.inv_owned.contains_key(tn)
                    && t["defensive_orders"].as_u64().unwrap_or(0) == 0
                    && !reserved.contains(tn)
                    && t["division_count"].as_u64().unwrap_or(0) + n
                        <= super::command_cap(&t["division_limit"], max, &plan["armies"])
            })
            .map(|t| {
                let there = t["main_state"]
                    .as_i64()
                    .and_then(|s| state.centers.get(&(s as i32)).copied());
                let d = match (here, there) {
                    (Some(p), Some(q)) => ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt(),
                    _ => 1.0e9,
                };
                (text(&t["army"]).to_string(), d)
            })
            .min_by(|x, y| x.1.total_cmp(&y.1));
        let Some((target, _)) = target else {
            state.skip(now, "cmerge", &name, 2 * DAY);
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_merge",
            json!({"source": name, "target": target}),
            "cs",
        )?;
        state.skip(now, "cmerge", &name, 2 * DAY);
        if ok {
            plan_military::forget_army(state, &name);
        }
        return Ok(Some(format!(
            "command: {name} ({n} division(s), no order, named by no operation) joins {target}, the nearest line army of an operation with room: {ok} {why}"
        )));
    }
    Ok(None)
}

fn merge_and_lead(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["armies"];
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let armies = list(&roster, "armies");
    let size = |name: &str| {
        armies
            .iter()
            .find(|a| text(&a["army"]) == name)
            .and_then(|a| a["division_count"].as_u64())
            .unwrap_or(0)
    };
    let present: HashSet<String> = armies
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    // 1. merges into formations
    if cfg["concentrate"] != json!(false)
        && !list(plan, "army_layout").is_empty()
        && !super::plan_strike::owns_armies(state, plan)
    {
        let max = cfg["max"].as_u64().unwrap_or(24);
        let formations: Vec<String> = list(plan, "army_layout")
            .iter()
            .map(|e| text(&e["name_hint"]).to_string())
            .filter(|h| !h.is_empty())
            .collect();
        let tasks: HashMap<String, String> = plan["_formations"]["tasks"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let nearest: HashSet<String> = strings(&plan["_formations"], "nearest")
            .into_iter()
            .collect();
        let formation_army = |state: &State, hint: &str| -> Option<String> {
            state
                .layout
                .get(hint)
                .filter(|a| !a.is_empty() && present.contains(*a))
                .cloned()
        };
        let playing: HashSet<String> = formations
            .iter()
            .filter_map(|h| formation_army(state, h))
            .collect();
        let theatre = theatre_states(plan);
        // the nearest formation needs state positions: after a restart the war step has not
        // read them yet (sk2: a Jubaland guard went to the Eritrean formation), so read the own
        // states once when an army stands where no position is known
        let unknown = armies.iter().any(|a| {
            a["main_state"]
                .as_i64()
                .is_some_and(|s| !state.centers.contains_key(&(s as i32)))
        });
        if unknown && !state.skipped(now, "command", "centers") {
            state.skip(now, "command", "centers", DAY);
            let tag = own_tag(state, tools, plan);
            if let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) {
                for row in list(&read, "states") {
                    if let (Some(id), Some(x), Some(z)) = (
                        row["state_id"].as_i64(),
                        row["x"].as_f64(),
                        row["z"].as_f64(),
                    ) {
                        state.centers.insert(id as i32, (x, z));
                    }
                }
            }
        }
        let reserve = strings(&plan["war"], "reserve");
        // divisions the sea transfers work on: their army is merged by plan_ship on landing
        // (live, pt1: a landed army folded into the North Strike here, and the
        // landing merge then moved the whole North Strike into the Gondar Group)
        let sailing = super::plan_ship::claimed(state);
        for a in armies {
            let name = text(&a["army"]).to_string();
            let n = a["division_count"].as_u64().unwrap_or(0);
            let ships = list(a, "divisions")
                .iter()
                .any(|d| d.as_str().is_some_and(|id| sailing.contains(id)));
            if n == 0
                || ships
                || state.op_owned.contains_key(&name)
                || playing.contains(&name)
                || reserve.contains(&name)
                || plan_military::invading(state, plan, &name)
                || state.skipped(now, "cmerge", &name)
            {
                continue;
            }
            let bound = state
                .layout
                .iter()
                .find(|(_, army)| **army == name)
                .map(|(h, _)| h.clone());
            let placed = match &bound {
                Some(h) if nearest.contains(h) => None,
                Some(h) => match tasks.get(h) {
                    Some(f) => Some(f.clone()),
                    None => continue, // a role of a plan that is not concentrated
                },
                None => None,
            };
            let here = a["main_state"].as_i64();
            // An army with no order at all (no front, offensive or defensive line) is a straggler
            // wherever it stands: it joins the nearest formation (w46e1/f1: Mitte
            // Brandenburg and Army 1 stood in Brandenburg with no order for the whole war,
            // outside the theatre, so nothing took them). An army with its own order outside the
            // theatre keeps it.
            let orderless = a["battle_plan_orders"].as_u64().unwrap_or(0) == 0
                && a["defensive_orders"].as_u64().unwrap_or(0) == 0
                && a["plan_executing"] != json!(true);
            if placed.is_none()
                && bound.is_none()
                && !orderless
                && !here.is_some_and(|s| theatre.contains(&s))
            {
                continue;
            }
            // The formations that may take it, best first: its task's formation; else the one
            // whose region (state, axis, covers, guard posts) holds the army's state, then the
            // one standing in the same state, then the nearest. A full formation is passed over
            // for the next one (g17b: Army 1-8 stood in Pomerania, the nearest
            // formations were full at 24 and nothing was merged, while Armee Nord, whose region
            // Pomerania is, held two divisions).
            let mut ranked: Vec<(String, (bool, f64))> = Vec::new();
            for h in &formations {
                let Some(f) = formation_army(state, h) else {
                    continue;
                };
                let entry = list(plan, "army_layout")
                    .iter()
                    .find(|e| text(&e["name_hint"]) == h.as_str());
                let covers = here.is_some_and(|s| {
                    entry.is_some_and(|e| {
                        e["state"].as_i64() == Some(s)
                            || ["axis", "covers", "guard_states_in_order"]
                                .iter()
                                .any(|k| ints(&e[*k]).contains(&s))
                    })
                });
                let there = armies
                    .iter()
                    .find(|x| text(&x["army"]) == f)
                    .and_then(|x| x["main_state"].as_i64());
                let d = match (here, there) {
                    (Some(x), Some(y)) if x == y => 0.0,
                    (Some(x), Some(y)) => {
                        match (
                            state.centers.get(&(x as i32)),
                            state.centers.get(&(y as i32)),
                        ) {
                            (Some(p), Some(q)) => {
                                ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt()
                            }
                            _ => 1.0e9,
                        }
                    }
                    _ => 1.0e9,
                };
                let first = placed.as_deref() == Some(h.as_str());
                if placed.is_some() && !first {
                    continue;
                }
                ranked.push((h.clone(), (!covers, d)));
            }
            ranked.sort_by(|a, b| (a.1 .0).cmp(&b.1 .0).then(a.1 .1.total_cmp(&b.1 .1)));
            // Never into an army that holds a standing order of its own: a reserve the war step
            // leaves alone, or an army with a fallback line or area defence. Joining divisions
            // cost the Army of Wello its area order (e2: Verified, then 0 orders
            // after two merges); the group goes to the next formation that can take it.
            let open: Vec<(String, String, u64)> = ranked
                .iter()
                .filter_map(|(h, _)| {
                    let target = formation_army(state, h)?;
                    let defended = armies.iter().any(|x| {
                        text(&x["army"]) == target
                            && x["defensive_orders"].as_u64().unwrap_or(0) > 0
                    });
                    // the target's own commander limit (the game's base plus his traits)
                    let cap = armies
                        .iter()
                        .find(|x| text(&x["army"]) == target)
                        .map_or(max, |x| super::command_cap(&x["division_limit"], max, cfg));
                    let room = cap.saturating_sub(size(&target));
                    (target != name && !reserve.contains(&target) && !defended && room > 0)
                        .then(|| (h.clone(), target, room))
                })
                .collect();
            let Some((hint, target, room)) = open.first().cloned() else {
                continue; // no formation has room, or the formation has no army yet
            };
            if room < n {
                // The best formation has room for part of the army: it is filled to strength
                // with some of its divisions (hoi4_army_detach into it); the rest go to the next
                // formation on a later tick.
                let ids: Vec<String> = strings(a, "divisions")
                    .into_iter()
                    .take((room as usize).min(18))
                    .collect();
                if ids.is_empty() {
                    continue;
                }
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_detach",
                    json!({"army": name, "divisions": ids, "into": target}),
                    "cf",
                )?;
                if !ok {
                    state.skip(now, "cmerge", &name, 2 * DAY);
                }
                return Ok(Some(format!(
                    "command: {} of {name}'s {n} division(s) fill {target} ({hint}) to strength: {ok} {why}",
                    ids.len()
                )));
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_merge",
                json!({"source": name, "target": target}),
                "cm",
            )?;
            if ok {
                if let Some(h) = bound {
                    state.layout.remove(&h);
                }
                state.war_guard.remove(&name);
                state.war_assign.remove(&name);
                state.war_stage.remove(&name);
                state.war_move.remove(&name);
                plan_military::forget_army(state, &name);
            } else {
                state.skip(now, "cmerge", &name, 2 * DAY);
            }
            return Ok(Some(format!(
                "command: {name} ({n} division(s)) merged into {target} ({hint}): {ok} {why}"
            )));
        }
    }
    // 2. a general for every army that has none
    lead_armies(state, tools, plan, lease, now, armies)
}

/// A general for every army that has none (the standing work of every plan, war-first or not:
/// [`leaders_step`] runs it in the tick's pass, [`merge_and_lead`] after its merges). The pick is
/// the formation's role fit ([`general_score`]); a general already leading is never moved; a
/// refused order rests that general and the army is re-decided with the next one in the same
/// pass (the cause is in the note), never a day later with the same name.
fn lead_armies(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    armies: &[Value],
) -> Result<Option<String>> {
    let cfg = &plan["armies"];
    let min_general = cfg["min_for_general"].as_u64().unwrap_or(1).max(1);
    let lost_pairs = fills_that_did_not_hold(state, armies);
    let lost: Vec<String> = lost_pairs
        .iter()
        .map(|(a, g)| format!("{a} ({g})"))
        .collect();
    // seat 301: the airborne army is one division on purpose (a drop's paratroopers) and is led
    // whatever its size (min_for_general 3 in cut9w8 left Fliegerdivision 7 without a general)
    let led = |a: &Value| {
        let n = a["division_count"].as_u64().unwrap_or(0);
        n >= min_general
            || (n > 0 && super::plan_airborne::is_airborne_army(&*state, plan, text(&a["army"])))
    };
    let leaderless: Vec<(String, Option<String>)> = armies
        .iter()
        .filter(|a| a["commander"].is_null())
        .filter(|a| led(a))
        .map(|a| text(&a["army"]).to_string())
        .filter(|n| !state.skipped(now, "cgen", n))
        .filter(|n| !state.done.contains_key(&format!("cgenstop:{n}")))
        .map(|n| {
            let hint = state
                .layout
                .iter()
                .find(|(_, a)| **a == n)
                .map(|(h, _)| h.clone());
            (n, hint)
        })
        .collect();
    if leaderless.is_empty() {
        let resting: Vec<String> = armies
            .iter()
            .filter(|a| a["commander"].is_null())
            .filter(|a| led(a))
            .map(|a| text(&a["army"]).to_string())
            .collect();
        let line = if resting.is_empty() {
            "every army with divisions has a general".to_string()
        } else {
            format!(
                "without a general, waiting for the next try: {}{}",
                resting.join(", "),
                lost_note(&lost)
            )
        };
        plan_military::set_note(state, "command", line);
        state.skip(now, "command", "armies", DAY / 2);
        return Ok(None);
    }
    let read = tools.call("hoi4_commanders", &json!({}))?;
    let tag = own_tag(state, tools, plan);
    let marshals: HashSet<String> = list(plan, "army_group")
        .iter()
        .flat_map(|g| match &g["marshal"] {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    let rows = list(&read, "commanders");
    // leaders the game hides now (their role's `visible` trigger does not hold) are never given
    // an army: the game would take them off again
    let hidden = hidden_now(state, tools, rows, now);
    let stopped = classify_lost(state, rows, &lost_pairs, now);
    let busy: HashSet<String> = rows
        .iter()
        .filter(|c| !c["assigned_to"].is_null())
        .map(|c| text(&c["name"]).to_string())
        .chain(
            armies
                .iter()
                .filter_map(|a| a["commander"].as_str().map(str::to_string)),
        )
        .collect();
    let usable = |state: &State, name: &str| {
        !name.is_empty()
            && !busy.contains(name)
            && !hidden.contains(name)
            && !state.skipped(now, "cgenx", name)
            && rows
                .iter()
                .find(|c| text(&c["name"]) == name)
                .is_none_or(|c| free_own(c, &tag))
    };
    let mut unfilled: Vec<String> = Vec::new();
    for (army, hint) in leaderless {
        if stopped.contains(&army) {
            continue;
        }
        let entry = hint.as_ref().and_then(|h| {
            list(plan, "army_layout")
                .iter()
                .find(|e| text(&e["name_hint"]) == h.as_str())
        });
        let strike = entry.is_none_or(|e| text(&e["role"]) != "guard");
        let mut wanted: Vec<String> = entry
            .map(|e| text(&e["general"]).to_string())
            .into_iter()
            .chain(strings(cfg, "generals"))
            .collect();
        let mut pool: Vec<&Value> = pickable(rows, &tag)
            .into_iter()
            .filter(|c| !marshals.contains(text(&c["name"])))
            .collect();
        // a field marshal is kept for an army group: plain generals first (value judgement; the
        // game's own AI scores a field marshal on a plain army at -500,
        // ARMY_LEADER_ASSIGN_FIELD_MARSHAL_TO_ARMY), a field marshal only when no general is free
        pool.sort_by_key(|c| {
            (
                is_field_marshal(c),
                std::cmp::Reverse(general_score(c, strike)),
            )
        });
        wanted.extend(pool.iter().map(|c| text(&c["name"]).to_string()));
        let Some(general) = wanted.into_iter().find(|g| usable(state, g)) else {
            state.skip(now, "cgen", &army, 7 * DAY);
            unfilled.push(army);
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": army, "general": general}),
            "cg",
        )?;
        if ok {
            // Filled: the vacancy is looked at again once the reads have settled, not a year
            // later. A verified fill can be undone (another order takes the general, the game
            // drops him): Armee Pommern's Hoth was verified at 1936.01.0x and the army read
            // without a general twelve seconds later, then stayed so for 147 days behind the
            // old 365-day rest (g92a). The fill is remembered so a loss names him.
            state.skip(now, "cgen", &army, 2 * DAY);
            state.done.insert(format!("cgenfill:{army}|{general}"), now);
            plan_military::set_note(
                state,
                "command",
                format!("general {general} -> {army}: {why}{}", lost_note(&lost)),
            );
        } else {
            // RE-DECIDED BY ITS CAUSE THE SAME DAY: a cause of this general (an unknown or
            // unavailable name) rests him and the army takes the next fit in the next pass; a
            // cause of the country (command power) holds the army until it can clear; any other
            // cause is looked at again within the same game day, not a day later
            let army_wait = match plan_military::code(&why) {
                "insufficient_command_power" => plan_military::cp_wait_days(&why) * DAY,
                "unknown_commander" | "commander_unavailable" | "not_assignable" => 0,
                _ => DAY / 4,
            };
            if army_wait > 0 {
                state.skip(now, "cgen", &army, army_wait);
            }
            // A name the commander list does not offer is not a general of this country now:
            // asking again next month only repeats the refusal.
            // A general whose role the game hides until a focus (Guderian and Hoth until
            // GER_adopt_new_panzer_doctrine) shows up later: look again in 60 days, not a year
            // (lint army.generals warns of the visible trigger).
            let wait = match plan_military::code(&why) {
                "unknown_commander" => 60,
                "insufficient_command_power" => plan_military::cp_wait_days(&why),
                _ => 30,
            };
            state.skip(now, "cgenx", &general, wait * DAY);
        }
        return Ok(Some(format!(
            "command: general {general} -> {army}: {ok} {why}"
        )));
    }
    if !unfilled.is_empty() {
        let free = pickable(rows, &tag).len();
        plan_military::set_note(
            state,
            "command",
            format!(
                "without a general: {}: no general to give ({free} free commander(s) read, each \
                 kept for an army group, leading, or resting after a refusal){}",
                unfilled.join(", "),
                lost_note(&lost)
            ),
        );
    }
    state.skip(now, "command", "armies", DAY / 2);
    Ok(None)
}

/// Fills that did not hold: an army the lane gave a general (verified) that reads without one
/// again. Each such general rests 30 days for that army's next fill (another general is tried:
/// the same order would meet the same cause), and the loss is named in the lane's note. A fill
/// that held (the army reads its general) is forgotten. Returns "army (general)" per loss.
fn fills_that_did_not_hold(state: &mut State, armies: &[Value]) -> Vec<(String, String)> {
    let fills: Vec<(String, String, String)> = state
        .done
        .keys()
        .filter_map(|k| {
            let rest = k.strip_prefix("cgenfill:")?;
            let (army, general) = rest.split_once('|')?;
            Some((k.clone(), army.to_string(), general.to_string()))
        })
        .collect();
    let mut lost = Vec::new();
    for (key, army, general) in fills {
        let Some(row) = armies.iter().find(|a| text(&a["army"]) == army) else {
            // the army is gone (merged, disbanded): nothing to learn
            state.done.remove(&key);
            continue;
        };
        match row["commander"].as_str() {
            Some(c) if !c.trim().is_empty() => {
                state.done.remove(&key);
            }
            _ => {
                state.done.remove(&key);
                lost.push((army, general));
            }
        }
    }
    lost
}

/// What a lost fill says, now that the roster is read: a general whose role the game hides
/// (`visible_when`) was given by mistake and the visibility filter keeps him out from now on;
/// any other loss has no known cause and is a fault to find, not a reason to try the next name.
/// The first such loss of an army rests that general 30 days and lets one other general try;
/// the second stops the fills of that army (`cgenstop:`) with the fault in the note, so a
/// vacancy is never filled in a loop (owner: no assign/unassign churn). Returns the armies whose
/// fills stop.
fn classify_lost(
    state: &mut State,
    rows: &[Value],
    lost: &[(String, String)],
    now: GameHour,
) -> HashSet<String> {
    let mut stopped: HashSet<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("cgenstop:").map(str::to_string))
        .collect();
    for (army, general) in lost {
        let row = rows.iter().find(|c| text(&c["name"]) == general.as_str());
        if row.is_some_and(|c| !c["visible_when"].is_null()) {
            plan_military::set_note(
                state,
                "command_lost",
                format!(
                    "{general} left {army}: the game hides his army role until {} (common/characters visible); he is not given an army while it does not hold",
                    row.map(|c| c["visible_when"].to_string()).unwrap_or_default()
                ),
            );
            continue;
        }
        state.skip(now, "cgenx", general, 30 * DAY);
        let prefix = format!("cgenlost:{army}#");
        let n = state.done.keys().filter(|k| k.starts_with(&prefix)).count() + 1;
        state.done.insert(format!("{prefix}{n}|{general}"), now);
        if n >= 2 {
            state.done.insert(format!("cgenstop:{army}"), now);
            stopped.insert(army.clone());
        }
        plan_military::set_note(
            state,
            "command_lost",
            format!(
                "FAULT: {general}'s verified fill of {army} did not stay and no hidden role explains it ({n} such loss(es) on this army){}",
                if n >= 2 {
                    "; the army gets no further general until the cause is fixed (no churn)"
                } else {
                    "; one other general is tried"
                }
            ),
        );
    }
    stopped
}

fn lost_note(lost: &[String]) -> String {
    if lost.is_empty() {
        String::new()
    } else {
        format!(
            "; verified fills that did not hold (the army reads without a general again; that \
             general rests 30 days): {}",
            lost.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_plan() -> Value {
        json!({
            "armies": {"generals": ["Messe"]},
            "army_layout": [
                {"name_hint": "N1", "state": 550, "role": "strike", "count": 6, "general": "Messe", "templates": ["a"]},
                {"name_hint": "N2", "state": 550, "role": "strike", "count": 3, "general": "Vecchiarelli", "templates": ["a"]},
                {"name_hint": "NG", "state": 550, "role": "guard", "count": 2, "general": "Biroli", "templates": ["b"], "guard_states_in_order": [550, 842]},
                {"name_hint": "GA", "state": 550, "role": "guard", "count": 1, "templates": ["b"], "guard_states_in_order": [908]},
                {"name_hint": "S1", "state": 559, "role": "strike", "count": 2, "general": "Baldassarre", "templates": ["c"]},
                {"name_hint": "SG", "state": 559, "role": "guard", "count": 1, "templates": ["c"], "guard_states_in_order": [559]},
                {"name_hint": "JG", "state": 844, "role": "guard", "count": 1, "templates": ["c"]}
            ],
            "hold_targets": [{"id": "h1", "army": "GA", "provinces": [1]}],
            "vp_targets": [{"province": 5, "state": 842, "army": "NG"}],
            "army_group": [{"id": "ag", "armies": ["N1", "N2", "NG"], "marshal": ["Graziani"]}]
        })
    }

    #[test]
    fn small_roles_become_tasks_of_a_few_formations_under_one_group() {
        let out = concentrate(&layout_plan()).unwrap();
        let hints: Vec<&str> = list(&out, "army_layout")
            .iter()
            .map(|e| text(&e["name_hint"]))
            .collect();
        assert_eq!(hints, ["N1", "N2", "S1"]);
        assert_eq!(out["_formations"]["tasks"]["NG"], "N1");
        assert_eq!(out["_formations"]["tasks"]["GA"], "N1");
        assert_eq!(out["_formations"]["tasks"]["SG"], "S1");
        // a task in a state no formation works in joins the nearest formation on the map
        assert_eq!(out["_formations"]["nearest"], json!(["JG"]));
        // the formation covers its tasks' states
        let covers = ints(&out["army_layout"][0]["covers"]);
        assert!(covers.contains(&842) && covers.contains(&908), "{covers:?}");
        // holds of tasks become the formation's front, vp targets name the formation
        assert!(out["hold_targets"][0]["army"].is_null());
        assert_eq!(out["hold_targets"][0]["task_of"], "N1");
        assert_eq!(out["vp_targets"][0]["army"], "N1");
        // the one group covers every formation and keeps its marshal list
        assert_eq!(out["army_group"][0]["armies"], json!(["N1", "N2", "S1"]));
        assert_eq!(out["army_group"][0]["marshal"], json!(["Graziani"]));
        // a concentrated plan stays as it is
        assert!(concentrate(&out).is_none());
    }

    #[test]
    fn plan_can_keep_its_layout_or_raise_the_cap() {
        let mut plan = layout_plan();
        plan["armies"]["concentrate"] = json!(false);
        assert!(concentrate(&plan).is_none());
        // a defender's hold keeps its guard posts as armies; its counter-attack concentrates
        let mut plan = layout_plan();
        plan["war"] = json!({"posture": "defend", "axes": []});
        assert!(concentrate(&plan).is_none());
        plan["war"]["axes"] = json!([[842]]);
        assert!(concentrate(&plan).is_some());
        let mut plan = layout_plan();
        plan["armies"]["max_per_group"] = json!(4);
        plan["armies"]["min_divisions"] = json!(1);
        let out = concentrate(&plan).unwrap();
        assert_eq!(list(&out, "army_layout").len(), 4);
        assert_eq!(out["_formations"]["tasks"]["GA"], "N1");
    }

    #[test]
    fn a_plan_without_a_group_gets_one_and_explicit_tasks_are_kept() {
        let mut plan = layout_plan();
        plan.as_object_mut().unwrap().remove("army_group");
        plan["army_layout"][1]["task_of"] = json!("S1");
        let out = concentrate(&plan).unwrap();
        assert_eq!(out["_formations"]["tasks"]["N2"], "S1");
        assert_eq!(out["army_group"][0]["id"], "ag_theatre");
        assert_eq!(out["army_group"][0]["armies"], json!(["N1", "NG", "S1"]));
    }

    #[test]
    fn generals_fit_the_role_and_marshals_are_kept_for_groups() {
        let attacker = json!({"skill": 3, "attack": 4, "defense": 1, "planning": 2, "logistics": 1, "traits": []});
        let defender = json!({"skill": 3, "attack": 1, "defense": 4, "planning": 1, "logistics": 2, "traits": ["trait_cautious"]});
        let marshal = json!({"skill": 3, "attack": 4, "defense": 1, "planning": 2, "logistics": 1, "traits": ["offensive_doctrine"]});
        assert!(general_score(&attacker, true) > general_score(&defender, true));
        assert!(general_score(&defender, false) > general_score(&attacker, false));
        assert!(general_score(&attacker, true) > general_score(&marshal, true));
    }

    use std::cell::RefCell;

    /// Replies by tool name; actions are Verified and recorded.
    struct Game {
        replies: HashMap<&'static str, Value>,
        actions: RefCell<Vec<(String, Value)>>,
        /// generals whose assignment the game refuses (unknown_commander)
        refuse: RefCell<HashSet<String>>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if args.get("request_id").is_some()
                && args["general"]
                    .as_str()
                    .is_some_and(|g| self.refuse.borrow().contains(g))
            {
                return Err(crate::error::Error::new(
                    "unknown_commander",
                    "refused by the fake",
                ));
            }
            if args.get("request_id").is_some() {
                self.actions
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(self.replies.get(name).cloned().unwrap_or_else(|| json!({})))
        }
    }
    fn game(replies: Vec<(&'static str, Value)>) -> Game {
        Game {
            replies: replies.into_iter().collect(),
            actions: RefCell::new(Vec::new()),
            refuse: RefCell::new(HashSet::new()),
        }
    }

    fn peace_roster(army_cmd: Value, group_fm: Value) -> Value {
        json!({"armies": [
            {"army": "Army 1", "division_count": 12, "commander": "Old", "army_group": "Army Group 1"},
            {"army": "Army 3", "division_count": 6, "commander": army_cmd, "army_group": "Army Group 1"}],
            "army_groups": [{"army_group": "Army Group 1", "field_marshal": group_fm}]})
    }

    fn peace_commanders() -> Value {
        json!({"commanders": [
            {"name": "Old", "id": "GER_old", "assigned_to": {"kind": "army", "name": "Army 1"}, "skill": 2},
            {"name": "Hoth", "id": "GER_hoth", "assigned_to": null, "skill": 4, "attack": 4, "planning": 3,
             "listed_in_panel_or_assigned": true, "promotion_needed_for_group": true},
            {"name": "Lenski", "id": "GER_lenski", "assigned_to": null, "skill": 2, "attack": 2,
             "listed_in_panel_or_assigned": true, "promotion_needed_for_group": true},
            {"name": "Bock", "id": "GER_bock", "assigned_to": null, "skill": 4, "planning": 4,
             "listed_in_panel_or_assigned": true, "promotion_needed_for_group": false}]})
    }

    /// The owner: divisions without generals in the test wars; a 1936 chain of a
    /// war-first plan created 8 armies and 2 groups in peace and sent no commander order in three
    /// and a half years (the commander work lived only in the war block). The standing command
    /// lane of a war-first pass leads a new army and its group the game day they appear, even
    /// right after the lane rested, and then writes the day's row with none left.
    #[test]
    fn a_war_first_plan_leads_an_army_and_group_made_in_peace_the_same_day() {
        let plan = json!({"war": {"me": "GER", "first": true}});
        let pass: Vec<&str> = super::super::lanes(&plan, true)
            .iter()
            .map(|(n, _)| *n)
            .collect();
        assert!(pass.contains(&"command"), "{pass:?}");
        let mut state = State::default();
        // the lane looked a moment ago and rested (every formation was led then)
        state.skip(1000, "command", "armies", DAY / 2);
        state.skip(1000, "gfm", "x", DAY);
        let tools = game(vec![
            ("hoi4_armies", peace_roster(Value::Null, Value::Null)),
            ("hoi4_commanders", peace_commanders()),
        ]);
        let out = leaders_step(&mut state, &tools, &plan, "l", 1001)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: general Hoth -> Army 3: true"),
            "{out}"
        );
        let out = leaders_step(&mut state, &tools, &plan, "l", 1002)
            .unwrap()
            .unwrap();
        assert!(out.contains("Bock"), "{out}");
        let (name, args) = tools.actions.borrow().last().cloned().unwrap();
        assert_eq!(
            (name.as_str(), &args["army"]),
            ("hoi4_army_commander", &json!("Army Group 1"))
        );
        // a fact for the cadence: the new formations wake the lane
        assert_eq!(
            unled_names(&peace_roster(Value::Null, Value::Null)).len(),
            2
        );
        // all led: no order, the day's row says none is without a commander
        let led = game(vec![(
            "hoi4_armies",
            peace_roster(json!("Hoth"), json!("Bock")),
        )]);
        assert!(leaders_step(&mut state, &led, &plan, "l", 1003)
            .unwrap()
            .is_none());
        assert!(
            led.actions.borrow().is_empty(),
            "a leader who leads is never moved"
        );
        assert!(state.skipped(1004, "command", "day_row"));
        let row = command_day_row(
            &state,
            &plan,
            &peace_roster(json!("Hoth"), json!("Bock")),
            1003,
        );
        assert_eq!(row["without_commander"], json!(0), "{row}");
        let row = command_day_row(
            &state,
            &plan,
            &peace_roster(Value::Null, json!("Bock")),
            1003,
        );
        assert_eq!(row["without_commander"], json!(1), "{row}");
        assert!(row["formations"][0]["reason"].as_str().is_some(), "{row}");
    }

    /// A refused assignment is re-decided by its cause in the same game day: a cause of the
    /// general (unknown, unavailable) rests him and the army takes the next fit in the next pass.
    #[test]
    fn a_refused_commander_order_is_re_decided_with_the_next_general_the_same_day() {
        let plan = json!({"war": {"me": "GER", "first": true}});
        let tools = game(vec![
            ("hoi4_armies", peace_roster(Value::Null, json!("Bock"))),
            ("hoi4_commanders", peace_commanders()),
        ]);
        tools.refuse.borrow_mut().insert("Hoth".into());
        let mut state = State::default();
        let out = leaders_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(out.contains("Hoth -> Army 3: false"), "{out}");
        assert!(
            !state.skipped(1001, "cgen", "Army 3"),
            "the army is not rested a day"
        );
        let out = leaders_step(&mut state, &tools, &plan, "l", 1001)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: general Lenski -> Army 3: true"),
            "{out}"
        );
    }

    #[test]
    fn a_straggler_at_war_joins_the_nearest_army_of_its_kind_even_without_concentration() {
        let plan = json!({"armies": {"concentrate": false},
            "operations": [{"id": "op", "formations": [{"army": "Armee Mitte", "role": "line"},
                {"army": "PG", "role": "mobile"}],
                "reserve": [{"army": "Armee Rhein"}]}]});
        let tools = game(vec![(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee Mitte", "division_count": 20, "battle_plan_orders": 0, "army_group": "Army Group 1", "motorization": 1, "main_state": 55},
                {"army": "PG", "division_count": 9, "battle_plan_orders": 1, "motorization": 1, "main_state": 64},
                {"army": "Armee Rhein", "division_count": 17, "battle_plan_orders": 0, "motorization": 0, "main_state": 55},
                {"army": "Mitte Brandenburg", "division_count": 2, "battle_plan_orders": 0, "motorization": 0, "main_state": 64}]}),
        )]);
        let mut state = State::default();
        state.done.insert("op:op:prep".into(), 900);
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        // infantry into the infantry army, never into the armour; the reserve row is left alone
        assert!(
            out.starts_with("command: Mitte Brandenburg (2 division(s), no order")
                && out.contains("joins Armee Mitte"),
            "{out}"
        );
        // no operation running: nothing
        let mut calm = State::default();
        let out = command_step(&mut calm, &tools, &plan, "l", 1000).unwrap();
        assert!(out.is_none_or(|o| !o.contains("no order")));
    }

    #[test]
    fn an_army_with_no_order_outside_the_theatre_joins_the_nearest_formation() {
        // w46e1/f1: Mitte Brandenburg (2 divisions) stood in Brandenburg with no order all war
        let plan = concentrate(&layout_plan()).unwrap();
        let tools = game(vec![(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Army 1", "division_count": 6, "commander": "Messe", "main_state": 550},
                {"army": "Army 2", "division_count": 3, "commander": "Vecchiarelli", "main_state": 550},
                {"army": "Army 3", "division_count": 2, "commander": "Baldassarre", "main_state": 559},
                {"army": "Stragglers", "division_count": 2, "commander": "X", "main_state": 1}]}),
        )]);
        let mut state = State::default();
        for (h, a) in [("N1", "Army 1"), ("N2", "Army 2"), ("S1", "Army 3")] {
            state.layout.insert(h.into(), a.into());
        }
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Stragglers (2 division(s)) merged into"),
            "{out}"
        );
    }

    #[test]
    fn task_armies_and_stray_armies_are_merged_into_their_formations() {
        let plan = concentrate(&layout_plan()).unwrap();
        let tools = game(vec![(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Army 1", "division_count": 6, "commander": "Messe", "main_state": 550},
                {"army": "Army 2", "division_count": 3, "commander": "Vecchiarelli", "main_state": 550},
                {"army": "Army 3", "division_count": 2, "commander": "Baldassarre", "main_state": 559},
                {"army": "Army 7", "division_count": 2, "commander": null, "main_state": 559},
                {"army": "Army 5", "division_count": 1, "commander": null, "main_state": 842},
                {"army": "Home", "division_count": 4, "commander": null, "main_state": 1,
                 "defensive_orders": 1}]}),
        )]);
        let mut state = State::default();
        for (h, a) in [
            ("N1", "Army 1"),
            ("N2", "Army 2"),
            ("S1", "Army 3"),
            ("GA", "Army 5"),
        ] {
            state.layout.insert(h.into(), a.into());
        }
        state.war_guard.insert("Army 5".into(), 908);
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Army 7 (2 division(s)) merged into Army 3 (S1)"),
            "{out}"
        );
        // (the game removes a merged army; this fake roster keeps listing it)
        state.skip(1000, "cmerge", "Army 7", DAY);
        let out = command_step(&mut state, &tools, &plan, "l", 1001)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Army 5 (1 division(s)) merged into Army 1 (N1)"),
            "{out}"
        );
        assert!(!state.layout.contains_key("GA") && !state.war_guard.contains_key("Army 5"));
        state.skip(1001, "cmerge", "Army 5", DAY);
        // a home army with its own order outside the theatre is never touched; no free general is known here, so
        // next comes the theatre's army group over the three formations
        let out = command_step(&mut state, &tools, &plan, "l", 1002)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("army group ag from Army 1, Army 2, Army 3: true"),
            "{out}"
        );
        assert!(!tools
            .actions
            .borrow()
            .iter()
            .any(|(n, a)| n == "hoi4_army_merge" && a["source"] == "Home"));
    }

    #[test]
    fn an_army_the_sea_transfers_work_on_is_not_merged_into_a_formation() {
        let plan = concentrate(&layout_plan()).unwrap();
        let tools = game(vec![(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Army 1", "division_count": 6, "commander": "Messe", "main_state": 550},
                {"army": "Army 2", "division_count": 3, "commander": "Vecchiarelli", "main_state": 550},
                {"army": "Army 3", "division_count": 2, "commander": "Baldassarre", "main_state": 559},
                {"army": "Army 7", "division_count": 2, "commander": null, "main_state": 559,
                    "divisions": ["d7a", "d7b"]},
                {"army": "Army 5", "division_count": 1, "commander": null, "main_state": 842}]}),
        )]);
        let mut state = State::default();
        for (h, a) in [
            ("N1", "Army 1"),
            ("N2", "Army 2"),
            ("S1", "Army 3"),
            ("GA", "Army 5"),
        ] {
            state.layout.insert(h.into(), a.into());
        }
        state.war_guard.insert("Army 5".into(), 908);
        super::super::plan_ship::claim(&mut state, "d7b");
        // Army 7 landed from a sea transfer: plan_ship merges it into its route's join army
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Army 5 (1 division(s)) merged into Army 1 (N1)"),
            "{out}"
        );
        assert!(!tools
            .actions
            .borrow()
            .iter()
            .any(|(n, a)| n == "hoi4_army_merge" && a["source"] == "Army 7"));
    }

    /// g17b: eight groups stood in Pomerania; the nearest formations were full at
    /// 24 and nothing was merged, while Armee Nord, whose region Pomerania is, held two.
    fn region_plan() -> Value {
        json!({
            "armies": {"max": 24},
            "war": {"theatre": [5, 56, 63, 64]},
            "army_layout": [
                {"name_hint": "Nord", "state": 5, "role": "strike", "count": 2, "general": "K", "covers": [5, 63]},
                {"name_hint": "West", "state": 56, "role": "strike", "count": 4, "general": "W"},
                {"name_hint": "Mitte", "state": 64, "role": "strike", "count": 6, "general": "M"}
            ]
        })
    }

    #[test]
    fn a_stray_army_joins_the_formation_of_its_region_past_full_ones_and_fills_it() {
        let plan = concentrate(&region_plan()).unwrap_or_else(region_plan);
        let roster = |nord: u64| {
            json!({"armies": [
                {"army": "Armee Nord", "division_count": nord, "commander": "K", "main_state": 5},
                {"army": "Armee West", "division_count": 24, "commander": "W", "main_state": 63},
                {"army": "Armee Mitte", "division_count": 24, "commander": "M", "main_state": 64},
                {"army": "Army 4", "division_count": 5, "commander": "Kesselring", "main_state": 63,
                    "divisions": ["a", "b", "c", "d", "e"]}]})
        };
        let mut state = State::default();
        for (h, a) in [
            ("Nord", "Armee Nord"),
            ("West", "Armee West"),
            ("Mitte", "Armee Mitte"),
        ] {
            state.layout.insert(h.into(), a.into());
        }
        // Armee West stands in the same state but is full: Armee Nord covers state 63
        let tools = game(vec![("hoi4_armies", roster(2))]);
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Army 4 (5 division(s)) merged into Armee Nord (Nord): true"),
            "{out}"
        );
        // Armee Nord has room for two only: two of them fill it, the rest wait for room
        let tools = game(vec![("hoi4_armies", roster(22))]);
        let mut state2 = State {
            layout: state.layout.clone(),
            ..State::default()
        };
        let out = command_step(&mut state2, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with(
                "command: 2 of Army 4's 5 division(s) fill Armee Nord (Nord) to strength: true"
            ),
            "{out}"
        );
        let sent = tools.actions.borrow();
        assert_eq!(sent[0].0, "hoi4_army_detach");
        assert_eq!(sent[0].1["divisions"], json!(["a", "b"]), "{:?}", sent[0].1);
        assert_eq!(sent[0].1["into"], json!("Armee Nord"));
        drop(sent);
        // every formation full: nothing moves
        let tools = game(vec![("hoi4_armies", roster(24))]);
        let mut state3 = State {
            layout: state.layout.clone(),
            ..State::default()
        };
        let _ = command_step(&mut state3, &tools, &plan, "l", 1000).unwrap();
        assert!(!tools
            .actions
            .borrow()
            .iter()
            .any(|(n, _)| n == "hoi4_army_merge" || n == "hoi4_army_detach"));
    }

    #[test]
    fn no_army_is_merged_into_one_holding_a_defensive_order() {
        let plan = concentrate(&layout_plan()).unwrap();
        // Army 3 (S1) holds an area defence: the stray Army 7 beside it is not merged into it
        let tools = game(vec![(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Army 1", "division_count": 6, "commander": "Messe", "main_state": 550},
                {"army": "Army 2", "division_count": 3, "commander": "Vecchiarelli", "main_state": 550},
                {"army": "Army 3", "division_count": 2, "commander": "Baldassarre", "main_state": 559,
                    "battle_plan_orders": 1, "defensive_orders": 1},
                {"army": "Army 7", "division_count": 2, "commander": null, "main_state": 559}]}),
        )]);
        let mut state = State::default();
        for (h, a) in [("N1", "Army 1"), ("N2", "Army 2"), ("S1", "Army 3")] {
            state.layout.insert(h.into(), a.into());
        }
        let out = command_step(&mut state, &tools, &plan, "l", 1000).unwrap();
        assert!(
            !tools
                .actions
                .borrow()
                .iter()
                .any(|(n, a)| n == "hoi4_army_merge" && a["target"] == "Army 3"),
            "{out:?}"
        );
    }

    #[test]
    fn a_task_far_from_every_formation_joins_the_nearest_on_the_map() {
        let plan = concentrate(&layout_plan()).unwrap();
        let tools = game(vec![
            (
                "hoi4_armies",
                json!({"armies": [
                {"army": "Army 1", "division_count": 6, "commander": "Messe", "main_state": 550},
                {"army": "Army 3", "division_count": 2, "commander": "Baldassarre", "main_state": 559},
                {"army": "Army 8", "division_count": 1, "commander": null, "main_state": 844}]}),
            ),
            (
                "hoi4_states",
                json!({"states": [
                {"state_id": 550, "x": 0.0, "z": 0.0},
                {"state_id": 559, "x": 100.0, "z": 0.0},
                {"state_id": 844, "x": 120.0, "z": 0.0}]}),
            ),
        ]);
        let plan = {
            let mut p = plan;
            p["war"] = json!({"me": "ITA"});
            p
        };
        let mut state = State::default();
        for (h, a) in [("N1", "Army 1"), ("S1", "Army 3"), ("JG", "Army 8")] {
            state.layout.insert(h.into(), a.into());
        }
        // the positions come from the own states read (none known after a restart)
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Army 8 (1 division(s)) merged into Army 3 (S1)"),
            "{out}"
        );
    }

    #[test]
    fn leaderless_armies_get_the_best_free_general_for_their_role() {
        let plan = json!({"war": {"me": "ITA"}, "armies": {"generals": ["Busy"]},
            "army_group": [{"id": "ag", "armies": ["X", "Y"], "marshal": ["Graziani"]}]});
        let tools = game(vec![
            (
                "hoi4_armies",
                json!({"armies": [
                {"army": "Army 9", "division_count": 1, "commander": null, "main_state": 1},
                {"army": "Army 1", "division_count": 5, "commander": "Busy", "main_state": 1}]}),
            ),
            (
                "hoi4_commanders",
                json!({"commanders": [
                {"name": "Busy", "id": "ITA_busy", "assigned_to": {"kind": "army", "name": "Army 1"}, "skill": 5},
                {"name": "Graziani", "id": "ITA_graziani", "assigned_to": null, "skill": 4, "attack": 4, "traits": ["offensive_doctrine"]},
                {"name": "Foreign", "id": "ETH_x", "assigned_to": null, "skill": 5, "attack": 5},
                {"name": "Weak", "id": "ITA_weak", "assigned_to": null, "skill": 1, "attack": 1},
                {"name": "Guillet", "id": "ITA_guillet", "assigned_to": null, "skill": 3, "attack": 3, "planning": 2}]}),
            ),
        ]);
        let mut state = State::default();
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        // never the busy one (no reassignment), the marshal candidate or a foreign commander
        assert!(
            out.starts_with("command: general Guillet -> Army 9: true"),
            "{out}"
        );
        // given once: the vacancy is looked at again only after the reads settle, and only
        // while the army reads without a general (a led army is never touched)
        assert!(state.skipped(1000 + DAY, "cgen", "Army 9"));
        assert!(!state.skipped(1000 + 3 * DAY, "cgen", "Army 9"));
    }

    /// g92a: a plan with no `armies` or `army_layout` key; Armee Pommern's verified
    /// general was gone again within seconds, and the 365-day rest after a fill left the army
    /// without a general for 147 days while free generals were listed. The vacancy is filled
    /// without a plan entry, a fill that did not hold is named and another general is tried.
    #[test]
    fn a_vacancy_is_filled_without_a_plan_entry_and_a_fill_that_did_not_hold_tries_another_general()
    {
        let plan = json!({"war": {"me": "GER"}});
        let commanders = json!({"commanders": [
            {"name": "Hermann Hoth", "id": "GER_hoth", "assigned_to": null, "skill": 4, "attack": 4},
            {"name": "Arno von Lenski", "id": "GER_lenski", "assigned_to": null, "skill": 2, "attack": 2}]});
        let leaderless = json!({"armies": [
            {"army": "Armee Pommern", "division_count": 5, "commander": null, "main_state": 1}]});
        let tools = game(vec![
            ("hoi4_armies", leaderless.clone()),
            ("hoi4_commanders", commanders.clone()),
        ]);
        let mut state = State::default();
        let out = command_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: general Hermann Hoth -> Armee Pommern: true"),
            "{out}"
        );
        // two days on the army reads without a general again: Hoth's fill did not hold
        let later = 1000 + 3 * DAY;
        let tools = game(vec![
            ("hoi4_armies", leaderless),
            ("hoi4_commanders", commanders),
        ]);
        let out = command_step(&mut state, &tools, &plan, "l", later)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: general Arno von Lenski -> Armee Pommern: true"),
            "{out}"
        );
        let note = plan_military::note_of(&state, "command").unwrap();
        assert!(
            note.contains("did not hold") && note.contains("Armee Pommern (Hermann Hoth)"),
            "{note}"
        );
        // every army led: the lane says so (the omission row quotes it, not the marshals' rule)
        let led = game(vec![(
            "hoi4_armies",
            json!({"armies": [{"army": "Armee Pommern", "division_count": 5,
                "commander": "Arno von Lenski", "main_state": 1}]}),
        )]);
        let _ = command_step(&mut state, &led, &plan, "l", later + 3 * DAY).unwrap();
        assert_eq!(
            plan_military::note_of(&state, "command"),
            Some("every army with divisions has a general")
        );
    }

    /// g92b: Armee Pommern got Hoth, Rommel, Manteuffel, Student, Hausser,
    /// Dietrich, Hell and Heinrici in turn, each verified and gone: all but Heinrici are hidden
    /// by their role's visible trigger in 1936. A hidden leader is never picked (the first fill
    /// is Heinrici), and an unexplained loss lets one other general try, then the fills stop.
    #[test]
    fn hidden_generals_are_never_given_an_army_and_lost_fills_do_not_cycle() {
        let plan = json!({"war": {"me": "GER"},
            "army_layout": [{"name_hint": "L_pommern", "general": "Hermann Hoth", "role": "strike"}]});
        let hidden = |name: &str, id: &str, skill: i64, when: Value| {
            json!({"name": name, "id": id, "assigned_to": null, "skill": skill, "attack": skill,
                   "visible_when": when})
        };
        let commanders = json!({"commanders": [
            hidden("Hermann Hoth", "GER_hermann_hoth", 3,
                   json!({"any": ["unread_trigger:has_global_flag", "focus_completed:GER_bribe_senior_officers"]})),
            hidden("Erwin Rommel", "GER_erwin_rommel", 4, json!("focus_completed:GER_adopt_new_panzer_doctrine")),
            hidden("Paul Hausser", "GER_paul_hausser", 4, json!("focus_completed:GER_strengthen_the_waffen_ss")),
            {"name": "Gotthard Heinrici", "id": "GER_gotthard_heinrici", "assigned_to": null, "skill": 2, "attack": 2},
            {"name": "Arno von Lenski", "id": "GER_arno_von_lenski", "assigned_to": null, "skill": 1, "attack": 1}]});
        let leaderless = json!({"armies": [
            {"army": "Armee Pommern", "division_count": 5, "commander": null, "main_state": 63}]});
        let mut state = State::default();
        state
            .layout
            .insert("L_pommern".into(), "Armee Pommern".into());
        let mut picks = Vec::new();
        let mut at = 1000;
        for _ in 0..4 {
            let tools = game(vec![
                ("hoi4_armies", leaderless.clone()),
                ("hoi4_commanders", commanders.clone()),
            ]);
            let _ = command_step(&mut state, &tools, &plan, "l", at).unwrap();
            for (_, args) in tools.actions.borrow().iter() {
                picks.push(text(&args["general"]).to_string());
            }
            at += 3 * DAY;
        }
        // the hidden ones never; Heinrici, lost without a cause, then one other, then nothing
        assert_eq!(picks, ["Gotthard Heinrici", "Arno von Lenski"], "{picks:?}");
        assert!(state.done.contains_key("cgenstop:Armee Pommern"));
        let note = plan_military::note_of(&state, "command_lost").unwrap();
        assert!(
            note.contains("FAULT") && note.contains("no churn"),
            "{note}"
        );
        // a hidden leader's trigger that holds makes him a candidate again (Rommel's focus done)
        let mut state = State::default();
        let row = hidden("Erwin Rommel", "GER_erwin_rommel", 4, json!(true));
        let tools = game(vec![]);
        assert!(role_visible(&mut state, &tools, &row, at));
        let row = hidden(
            "Hermann Hoth",
            "GER_hermann_hoth",
            3,
            json!("unread_trigger:has_global_flag"),
        );
        assert!(!role_visible(&mut state, &tools, &row, at));
    }

    #[test]
    fn generals_come_from_the_rows_the_commander_list_showed() {
        // The leader list also names characters who are not generals now; they outrank the
        // real ones on paper and the game's list never offers them.
        let plan = json!({"war": {"me": "ITA"}, "armies": {}});
        let roster = |listed: bool| {
            game(vec![
                (
                    "hoi4_armies",
                    json!({"armies": [
                    {"army": "Guard", "division_count": 3, "commander": null, "main_state": 1}]}),
                ),
                (
                    "hoi4_commanders",
                    json!({"commanders": [
                    {"name": "Messe", "id": "ITA_messe", "skill": 4,
                        "assigned_to": {"kind": "army", "name": "Strike"},
                        "listed_in_panel_or_assigned": true},
                    {"name": "Later Hero", "id": "ITA_hero", "assigned_to": null, "skill": 5,
                        "attack": 5, "available": null, "listed_in_panel_or_assigned": false},
                    {"name": "Bastico", "id": "ITA_bastico", "assigned_to": null, "skill": 1,
                        "attack": 1, "available": null, "listed_in_panel_or_assigned": listed}]}),
                ),
            ])
        };
        let out = command_step(&mut State::default(), &roster(true), &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: general Bastico -> Guard: true"),
            "{out}"
        );
        // the list was never seen (only assigned rows are known): every free row may be tried
        let out = command_step(&mut State::default(), &roster(false), &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: general Later Hero -> Guard: true"),
            "{out}"
        );
    }

    /// pr193b (1938.09.01-1939.03.03): Panzergruppe Ost (Panzer-Division (M)) led by
    /// Weichs (skill 4, cavalry_officer); Guderian (skill 4, armor_officer, panzer_leader; base
    /// values from the character files) and Rundstedt (a plan marshal) led nothing. Guderian takes
    /// the Panzergruppe once; the next week nothing moves; the plan's own general is never replaced.
    #[test]
    fn a_stronger_free_general_takes_a_weaker_generals_formation_once() {
        let plan = json!({"war": {"me": "GER"},
            "templates": [{"name": "Panzer-Division (M)", "role": "armour",
                "regiments": [["motorized"], ["medium_armor"]]}],
            "army_layout": [
                {"name_hint": "Panzergruppe Ost", "role": "strike", "general": "Erich von Manstein",
                 "templates": ["Panzer-Division (M)"]},
                {"name_hint": "Armee Pommern", "role": "strike", "general": "Albert Kesselring",
                 "templates": ["Infanterie-Division"]},
                {"name_hint": "Panzergruppe Nord", "role": "strike", "general": "Heinz Guderian",
                 "templates": ["Panzer-Division (M)"]}],
            "army_group": [{"id": "ag", "armies": ["Armee Pommern"], "marshal": ["Gerd von Rundstedt"]}]});
        let commander = |name: &str, assigned: Option<&str>, skill: i64, traits: &[&str]| {
            json!({"name": name, "id": format!("GER_{name}"), "skill": skill, "traits": traits,
                "assigned_to": assigned.map(|a| json!({"kind": "army", "name": a})),
                "listed_in_panel_or_assigned": true, "available": assigned.is_none()})
        };
        let tools = || {
            game(vec![
                (
                    "hoi4_armies",
                    json!({"armies": [
                        {"army": "Panzergruppe Ost", "division_count": 7, "commander": "Maximilian von Weichs"},
                        {"army": "Armee Pommern", "division_count": 18, "commander": "Erich von Manstein"}]}),
                ),
                (
                    "hoi4_commanders",
                    json!({"commanders": [
                        commander("Maximilian von Weichs", Some("Panzergruppe Ost"), 4, &["cavalry_officer"]),
                        commander("Erich von Manstein", Some("Armee Pommern"), 4, &["infantry_officer"]),
                        commander("Heinz Guderian", None, 4, &["brilliant_strategist", "armor_officer", "panzer_leader"]),
                        commander("Gerd von Rundstedt", None, 5, &["old_guard"]),
                        commander("Walter Model", None, 3, &["armor_officer"])]}),
                ),
            ])
        };
        let mut state = State::default();
        state
            .layout
            .insert("Panzergruppe Ost".into(), "Panzergruppe Ost".into());
        state
            .layout
            .insert("Armee Pommern".into(), "Armee Pommern".into());
        let t = tools();
        let out = upgrade_step(&mut state, &t, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("command: Heinz Guderian (skill 4, 2 of the formation's traits) takes Panzergruppe Ost from Maximilian von Weichs"),
            "{out}"
        );
        let (name, args) = t.actions.borrow().last().cloned().unwrap();
        assert_eq!(name, "hoi4_army_commander");
        assert_eq!(args["general"], json!("Heinz Guderian"));
        // chosen once: a week later (the read still shows Weichs) nothing is changed again
        let t = tools();
        assert!(upgrade_step(&mut state, &t, &plan, "l", 1000 + 8 * DAY)
            .unwrap()
            .is_none());
        assert!(t.actions.borrow().is_empty());
        // Rundstedt (a plan marshal) and Model (weaker) are never the pick; Pommern's general
        // is weaker than nobody free who is not a marshal
        assert!(!stronger(
            &commander("Walter Model", None, 3, &["armor_officer"]),
            &commander("Erich von Manstein", None, 4, &[]),
            true,
            false
        ));
    }

    #[test]
    fn a_group_without_a_free_listed_marshal_takes_the_best_free_field_marshal() {
        let plan = json!({"war": {"me": "ITA"},
            "army_group": [{"id": "ag", "armies": ["A", "B"]}]});
        let tools = game(vec![
            (
                "hoi4_armies",
                json!({
                "armies": [
                    {"army": "A", "division_count": 5, "commander": "x", "army_group": "Army Group 1"},
                    {"army": "B", "division_count": 5, "commander": "y", "army_group": "Army Group 1"}],
                "army_groups": [{"army_group": "Army Group 1", "field_marshal": null}]}),
            ),
            (
                "hoi4_commanders",
                json!({"commanders": [
                {"name": "Plain", "id": "ITA_plain", "assigned_to": null, "skill": 3, "traits": []},
                {"name": "Graziani", "id": "ITA_graziani", "assigned_to": null, "skill": 2, "traits": ["offensive_doctrine"]}]}),
            ),
        ]);
        let mut state = State::default();
        let out = plan_military::army_group_step(&mut state, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(out.contains("field marshal Graziani: true"), "{out}");
        let (name, args) = tools.actions.borrow().last().cloned().unwrap();
        assert_eq!(
            (name.as_str(), &args["army"]),
            ("hoi4_army_commander", &json!("Army Group 1"))
        );
    }

    fn leader(name: &str, promote: bool, skill: i64, traits: &[&str]) -> Value {
        json!({"name": name, "id": format!("GER_{name}"), "assigned_to": null,
            "listed_in_panel_or_assigned": true, "available": true,
            "promotion_needed_for_group": promote, "skill": skill, "traits": traits})
    }

    #[test]
    fn a_leaderless_group_gets_a_free_field_marshal_before_any_promotion_and_once() {
        // g17n/g17o: "Army Group 2" (63 divisions) fought Poland and the West without a field
        // marshal; the plan's army_group entry was marked led by an earlier run
        let plan = json!({"war": {"me": "GER"},
            "army_group": [{"id": "ag_ost", "armies": ["A", "B"], "marshal": ["Hoepner", "Bock"]}]});
        let mut st = State::default();
        st.done.insert("agrp:ag_ost".into(), 1);
        st.done.insert("agfm:ag_ost".into(), 1);
        let tools = game(vec![
            (
                "hoi4_armies",
                json!({
                "armies": [
                    {"army": "A", "division_count": 30, "commander": "x", "army_group": "Army Group 2"},
                    {"army": "B", "division_count": 33, "commander": "y", "army_group": "Army Group 2"}],
                "army_groups": [{"army_group": "Army Group 2", "field_marshal": null}]}),
            ),
            (
                "hoi4_commanders",
                json!({"commanders": [
                    // a plain general the plan names first, and two field marshals
                    leader("Hoepner", true, 5, &[]),
                    leader("Leeb", false, 4, &[]),
                    leader("Bock", false, 3, &["offensive_doctrine"])]}),
            ),
        ]);
        let out = command_step(&mut st, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(out.contains("led by field marshal Bock: true"), "{out}");
        let (name, args) = tools.actions.borrow().last().cloned().unwrap();
        assert_eq!(name, "hoi4_army_commander");
        assert_eq!(args["army"], json!("Army Group 2"));
        assert!(args.get("reassign").is_none(), "never moves a leader");
        // read once a game day
        assert!(command_step(&mut st, &tools, &plan, "l", 1001)
            .unwrap()
            .is_none());
        // the switch
        let off = json!({"manage": {"off": ["group_marshals"]}, "war": {"me": "GER"}});
        let mut fresh = State::default();
        assert!(
            plan_military::group_marshal_step(&mut fresh, &tools, &off, "l", 1000)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_closed_commander_list_tries_the_named_marshal_who_leads_no_group() {
        // w46a1: the list closed, the read knew only the leaders in command, Army
        // Group 2 stayed without a field marshal for the whole war
        let plan = json!({"war": {"me": "GER"},
            "operations": [{"id": "op_low", "marshals": ["Rundstedt", "Bock"]}]});
        let tools = game(vec![
            (
                "hoi4_armies",
                json!({
                "armies": [{"army": "A", "division_count": 23, "commander": "x", "army_group": "Army Group 2"},
                           {"army": "B", "division_count": 40, "commander": "y", "army_group": "Army Group 1"}],
                "army_groups": [{"army_group": "Army Group 2", "field_marshal": null},
                                {"army_group": "Army Group 1", "field_marshal": "Rundstedt"}]}),
            ),
            (
                "hoi4_commanders",
                json!({"leader_roster_read": false, "commander_list_open": false, "commanders": [
                    {"name": "Rundstedt", "assigned_to": {"kind": "army_group", "name": "Army Group 1"}}]}),
            ),
        ]);
        let mut st = State::default();
        let out = plan_military::group_marshal_step(&mut st, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("Army Group 2 (23 divisions) led by field marshal Bock"),
            "{out}"
        );
    }

    #[test]
    fn a_promotion_comes_only_when_no_field_marshal_is_free() {
        let skip = |_: &str| false;
        let named = vec!["Hoepner".to_string()];
        let both = [
            leader("Hoepner", true, 5, &[]),
            leader("Leeb", false, 2, &[]),
        ];
        assert_eq!(
            plan_military::marshal_pick(&both, "GER", &named, &skip),
            Some(("Leeb".to_string(), false))
        );
        let gens = [
            leader("Hoepner", true, 2, &[]),
            leader("Hoth", true, 5, &[]),
        ];
        assert_eq!(
            plan_military::marshal_pick(&gens, "GER", &named, &skip),
            Some(("Hoepner".to_string(), true)),
            "the plan's named general before the best one"
        );
        let refused = |n: &str| n == "Hoepner";
        assert_eq!(
            plan_military::marshal_pick(&gens, "GER", &named, &refused),
            Some(("Hoth".to_string(), true))
        );
        // armies take plain generals; a field marshal is kept for the groups
        let fm = leader("Leeb", false, 9, &[]);
        assert!(is_field_marshal(&fm) && !is_field_marshal(&leader("Hoth", true, 1, &[])));
    }
}
