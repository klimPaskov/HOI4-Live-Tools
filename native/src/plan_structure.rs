//! THE COMMAND STRUCTURE (coordinator 9, 11 Dec 2026, J3d item 5). The owner, on the J3d screen
//! of 1940.05.01: 22 armies for 173 divisions (8 would hold them at a limit of 24), 11 of six
//! divisions or fewer, 3 without a general, 15 of 22 in no army group. Armies had been made by
//! many steps (layout roles, second echelons, gathers into a new army, a temporary army per
//! lost state) and nothing folded them back.
//!
//! One invariant read from the game, worked out by [`plan_structure`] (pure) and carried out
//! one order a call by [`structure_step`]:
//! - standing armies are what the divisions need at the commanders' limits; an under-strength
//!   army (fewer than half its limit) that no plan item names and no task holds is merged into
//!   an army on the same front (a state in common) with room, an army in a group first, the
//!   fuller first; never while either executes an offensive (a merge costs nothing then);
//! - task armies stay for a named task in progress: an army holding a naval invasion or a
//!   paradrop order, an invasion that holds its army, a volunteers force, a formation the plan
//!   names on its own (a garrison or guard no operation or plan group takes), an operation's
//!   second echelon, an own-soil containment's temporary army, and the armies a plan group not
//!   yet formed waits for;
//! - every army gets a general, chosen once (the merge frees the source's);
//! - every other army sits in an army group: the ungrouped ones form groups filled to the
//!   field marshal's army limit before another is made (the last keeps two armies); the field
//!   marshal step leads the new group. An army is never moved out of a group.
//!
//! The rule orders only while the roster is bloated: more armies than twice what the divisions
//! need at their limits. Every order says why; the armies kept outside the rule are listed with
//! their reason.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};

use super::{list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;

/// The army limit of a group when the read does not show one (FIELD_MARSHAL_ARMIES_CAP).
const GROUP_LIMIT: usize = 5;
/// The division limit of an army when the read does not show one.
const ARMY_LIMIT: i64 = 24;

/// What the structure rule orders and keeps, and the counts it leaves.
#[derive(Debug, Default)]
pub(super) struct Structure {
    /// (source, target, why)
    pub merges: Vec<(String, String, String)>,
    /// armies without a general after the merges
    pub generals: Vec<String>,
    /// new groups, each of 2 or more armies
    pub groups: Vec<Vec<String>>,
    /// (army, why it stays as it is)
    pub kept: Vec<(String, String)>,
    pub armies_after: usize,
    pub no_group_after: Vec<String>,
}

struct Army {
    name: String,
    divisions: i64,
    limit: i64,
    group: Option<String>,
    general: bool,
    states: BTreeSet<i64>,
    busy: bool,
}

/// The rule's orders for the roster `roster`. `named`: armies a plan item names (never merged
/// away: the plan binds them). `tasks`: army -> the task in progress that keeps it apart. Pure.
pub(super) fn plan_structure(
    roster: &Value,
    named: &HashSet<String>,
    tasks: &HashMap<String, String>,
) -> Structure {
    let mut tasks = tasks.clone();
    let group_names: HashSet<&str> = list(roster, "army_groups")
        .iter()
        .map(|g| text(&g["army_group"]))
        .collect();
    let mut armies: Vec<Army> = list(roster, "armies")
        .iter()
        // a row the read lists under armies that is a group is no army
        .filter(|r| !group_names.contains(text(&r["army"])))
        .map(|r| {
            let name = text(&r["army"]).to_string();
            for o in list(r, "plan") {
                let task = match text(&o["kind"]) {
                    "kind_3" => Some("a naval invasion order"),
                    "paradrop" => Some("a paradrop order"),
                    _ => None,
                };
                if let Some(t) = task {
                    tasks.entry(name.clone()).or_insert_with(|| t.to_string());
                }
            }
            Army {
                divisions: r["division_count"].as_i64().unwrap_or(0),
                limit: r["division_limit"].as_i64().unwrap_or(ARMY_LIMIT),
                group: r["army_group"].as_str().map(str::to_string),
                general: !text(&r["commander"]).is_empty(),
                states: r["states"]
                    .as_object()
                    .map(|m| m.keys().filter_map(|k| k.parse().ok()).collect())
                    .unwrap_or_default(),
                busy: !super::plan_operation::executing_targets(roster, r).is_empty(),
                name,
            }
        })
        .collect();
    let mut out = Structure::default();
    // 1. merges: the smallest first, into a neighbour with room
    let mut order: Vec<usize> = (0..armies.len()).collect();
    order.sort_by_key(|i| armies[*i].divisions);
    let mut gone: HashSet<usize> = HashSet::new();
    let mut took: HashSet<usize> = HashSet::new();
    for i in order {
        let a = &armies[i];
        if took.contains(&i) || a.divisions * 2 >= a.limit {
            continue;
        }
        let why_not = if let Some(t) = tasks.get(&a.name) {
            Some(format!("task army: {t}"))
        } else if named.contains(&a.name) {
            Some("the plan names it".to_string())
        } else if a.busy {
            Some("executes an offensive (no merge mid-offensive)".to_string())
        } else {
            None
        };
        if let Some(w) = why_not {
            out.kept.push((a.name.clone(), w));
            continue;
        }
        let target = (0..armies.len())
            .filter(|j| *j != i && !gone.contains(j))
            .filter(|j| {
                let b = &armies[*j];
                !tasks.contains_key(&b.name)
                    && !b.busy
                    && b.divisions + a.divisions <= b.limit
                    && b.states.intersection(&a.states).next().is_some()
            })
            .max_by_key(|j| (armies[*j].group.is_some(), armies[*j].divisions));
        let Some(j) = target else {
            out.kept.push((
                a.name.clone(),
                "no army on its front has room for its divisions".to_string(),
            ));
            continue;
        };
        let (src, n, st) = (a.name.clone(), a.divisions, a.states.clone());
        let b = &mut armies[j];
        out.merges.push((
            src,
            b.name.clone(),
            format!(
                "{n} division(s), under half its limit, on the front of {} ({} divisions after)",
                b.name,
                b.divisions + n
            ),
        ));
        b.divisions += n;
        b.states.extend(st);
        gone.insert(i);
        took.insert(j);
    }
    let left: Vec<&Army> = armies
        .iter()
        .enumerate()
        .filter(|(i, _)| !gone.contains(i))
        .map(|(_, a)| a)
        .collect();
    out.armies_after = left.len();
    // 2. a general for every army that stays
    out.generals = left
        .iter()
        .filter(|a| !a.general)
        .map(|a| a.name.clone())
        .collect();
    // 3. the ungrouped armies that are no task form groups filled to the limit
    let limit = list(roster, "army_groups")
        .iter()
        .filter_map(|g| g["army_limit"].as_u64())
        .max()
        .map_or(GROUP_LIMIT, |n| n as usize)
        .max(2);
    let mut free: Vec<&Army> = Vec::new();
    for a in left.iter().filter(|a| a.group.is_none()) {
        match tasks.get(&a.name) {
            Some(t) => {
                out.kept.push((a.name.clone(), format!("no group: task army ({t})")));
                out.no_group_after.push(a.name.clone());
            }
            None if a.busy => {
                out.kept.push((
                    a.name.clone(),
                    "no group yet: executes an offensive".to_string(),
                ));
                out.no_group_after.push(a.name.clone());
            }
            None => free.push(a),
        }
    }
    // the largest first, so the first group holds the most divisions
    free.sort_by_key(|a| std::cmp::Reverse(a.divisions));
    // a read that does not list the groups cannot say which army is outside one
    if !roster["army_groups"].is_array() {
        free.clear();
    }
    let mut rest: &[&Army] = &free;
    while rest.len() >= 2 {
        let mut take = rest.len().min(limit);
        if rest.len() - take == 1 {
            take -= 1;
        }
        out.groups
            .push(rest[..take].iter().map(|a| a.name.clone()).collect());
        rest = &rest[take..];
    }
    for a in rest {
        out.kept.push((
            a.name.clone(),
            "no group: the only ungrouped army left (a group needs two)".to_string(),
        ));
        out.no_group_after.push(a.name.clone());
    }
    out
}

/// The armies the plan names (operations' formations, plan groups, the layout, invasions,
/// volunteers), resolved through the layout bindings; and the task armies in progress with
/// their task (the read's naval-invasion and paradrop orders are added by [`plan_structure`]).
pub(super) fn named_and_tasks(
    state: &State,
    plan: &Value,
    roster: &Value,
) -> (HashSet<String>, HashMap<String, String>) {
    let resolve = |h: &str| {
        state
            .layout
            .get(h)
            .filter(|a| !a.is_empty())
            .cloned()
            .unwrap_or_else(|| h.to_string())
    };
    let mut named = HashSet::new();
    let mut tasks = HashMap::new();
    let mut in_ops_or_groups = HashSet::new();
    for o in list(plan, "operations") {
        for f in list(o, "formations") {
            let a = resolve(text(&f["army"]));
            in_ops_or_groups.insert(a.clone());
            named.insert(a);
        }
    }
    for g in list(plan, "army_group") {
        let id = super::item_id(g).unwrap_or_default();
        let armies: Vec<String> = strings(g, "armies").iter().map(|h| resolve(h)).collect();
        let groups: HashSet<Option<&str>> = armies
            .iter()
            .filter_map(|a| {
                list(roster, "armies")
                    .iter()
                    .find(|r| text(&r["army"]) == a)
            })
            .map(|r| r["army_group"].as_str())
            .collect();
        let formed = state.done.contains_key(&format!("agrp:{id}"))
            || (groups.len() == 1 && !groups.contains(&None));
        for a in armies {
            if !formed {
                let gname = text(&g["name"]);
                tasks.entry(a.clone()).or_insert_with(|| {
                    format!(
                        "waits for the plan's group {}",
                        if gname.is_empty() { &id } else { gname }
                    )
                });
            }
            in_ops_or_groups.insert(a.clone());
            named.insert(a);
        }
    }
    for e in list(plan, "army_layout") {
        let a = resolve(text(&e["name_hint"]));
        if !in_ops_or_groups.contains(&a) {
            tasks.entry(a.clone()).or_insert_with(|| {
                format!(
                    "the plan's own formation {} ({})",
                    text(&e["name_hint"]),
                    text(&e["role"])
                )
            });
        }
        named.insert(a);
    }
    for i in list(plan, "invasions") {
        for h in strings(i, "armies") {
            named.insert(resolve(&h));
        }
    }
    for (army, inv) in &state.inv_owned {
        tasks
            .entry(army.clone())
            .or_insert_with(|| format!("the landing {inv}"));
    }
    // an operation's second echelon (fed forward into its line by the operation itself) and an
    // own-soil containment's temporary army (its divisions go home when the state is ours)
    for (k, a) in &state.layout {
        if let Some(rest) = k.strip_prefix("echelon:") {
            let op = rest.split(':').next().unwrap_or_default();
            tasks
                .entry(a.clone())
                .or_insert_with(|| format!("the second echelon of {op}"));
        }
    }
    for (lost, t) in &state.oblige.temp_armies {
        tasks
            .entry(t.name.clone())
            .or_insert_with(|| format!("the containment of the lost state {lost}"));
    }
    for v in list(plan, "volunteers") {
        for f in list(&v["form"], "armies") {
            let a = resolve(text(&f["army"]));
            tasks
                .entry(a.clone())
                .or_insert_with(|| "a volunteers force".to_string());
            named.insert(a);
        }
    }
    named.retain(|a| !a.is_empty());
    tasks.retain(|a, _| !a.is_empty());
    (named, tasks)
}

/// One order of the structure rule a call, at most every half game day; each order at most once
/// a game day (a refusal waits a day), a general chosen once per army.
pub(super) fn structure_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if plan["armies"]["structure"] == json!(false) || state.skipped(now, "structure", "x") {
        return Ok(None);
    }
    state.skip(now, "structure", "x", DAY / 2);
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        return Ok(None);
    };
    // BLOAT IS THE TRIGGER: the rule orders only while the armies are more than twice what
    // the divisions need at their limits (J3d: 22 armies for 173 divisions, 8 needed); a lean
    // roster is the plan's own layout, its generals and groups the command step's
    let rows = list(&roster, "armies");
    let divisions: i64 = rows
        .iter()
        .map(|r| r["division_count"].as_i64().unwrap_or(0))
        .sum();
    let needed = (divisions + ARMY_LIMIT - 1) / ARMY_LIMIT;
    if (rows.len() as i64) <= 2 * needed.max(1) {
        return Ok(None);
    }
    let (named, tasks) = named_and_tasks(state, plan, &roster);
    let s = plan_structure(&roster, &named, &tasks);
    let kept: Vec<String> = s.kept.iter().map(|(a, w)| format!("{a}: {w}")).collect();
    super::plan_military::set_note(
        state,
        "structure",
        format!(
            "{} armies -> {}; kept: {}",
            list(&roster, "armies").len(),
            s.armies_after,
            if kept.is_empty() {
                "none".to_string()
            } else {
                kept.join("; ")
            }
        ),
    );
    for (src, tgt, why) in &s.merges {
        let k = format!("merge:{src}");
        if state.skipped(now, "structure", &k) {
            continue;
        }
        state.skip(now, "structure", &k, DAY);
        let (ok, res) = state.act(
            tools,
            lease,
            "hoi4_army_merge",
            json!({"source": src, "target": tgt}),
            "st",
        )?;
        return Ok(Some(format!(
            "structure: {src} merged into {tgt} ({why}): {ok} {res}"
        )));
    }
    for army in &s.generals {
        let k = format!("structure:gen:{army}");
        if state.done.contains_key(&k) || state.skipped(now, "structure", &k) {
            continue;
        }
        state.skip(now, "structure", &k, DAY);
        let Some(general) = super::plan_operation::free_general(state, tools, plan) else {
            continue;
        };
        let (ok, res) = state.act(
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": army, "general": general}),
            "st",
        )?;
        if ok {
            state.done.insert(k, now);
        }
        return Ok(Some(format!(
            "structure: {general} leads {army} (an army without a general): {ok} {res}"
        )));
    }
    for g in &s.groups {
        let k = format!("group:{}", g.join("+"));
        if state.skipped(now, "structure", &k) {
            continue;
        }
        state.skip(now, "structure", &k, DAY);
        let (ok, res) = state.act(
            tools,
            lease,
            "hoi4_army_group_create",
            json!({"armies": g}),
            "st",
        )?;
        return Ok(Some(format!(
            "structure: army group of {} (armies outside any group; the field marshal step leads it): {ok} {res}",
            g.join(", ")
        )));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// J3d item 5 (the owner on the 1940.05.01 screen: 22 armies for 173 divisions, 3 without a
    /// general, 15 outside a group): from the recorded armies read, the plan's army items and
    /// the run's layout bindings, after the rule's orders the armies are fewer, none is without
    /// a general, and the armies outside a group are task armies only.
    #[test]
    fn j3d_the_command_structure_folds_small_armies_and_groups_the_rest() {
        let fx: Value = serde_json::from_str(include_str!(
            "../tests/replay/live-j3d/structure_reads.json"
        ))
        .unwrap();
        let roster = &fx["hoi4_armies"];
        let mut state = State::default();
        for (k, v) in fx["layout"].as_object().unwrap() {
            state.layout.insert(k.clone(), text(v).to_string());
        }
        let (named, tasks) = named_and_tasks(&state, &fx["plan"], roster);
        let s = plan_structure(roster, &named, &tasks);
        let before = list(roster, "armies");
        assert_eq!(before.len(), 22);
        let no_general_before = before
            .iter()
            .filter(|r| text(&r["commander"]).is_empty())
            .count();
        assert_eq!(no_general_before, 3);
        // fewer armies: the six small unnamed ones fold into their neighbours (22 -> 16; the
        // other 16 hold 12 or more divisions, or a task, or the plan names them)
        assert_eq!(s.armies_after, 16, "{s:?}");
        assert_eq!(s.merges.len(), 6);
        let merged: HashSet<&str> = s.merges.iter().map(|(a, _, _)| a.as_str()).collect();
        assert!(merged.contains("Army 15") && merged.contains("Army 12"), "{s:?}");
        // a plan-named or task army is never merged away
        assert!(merged.iter().all(|a| !named.contains(*a)));
        // every army that stays and has no general gets one
        let stays: Vec<&Value> = before
            .iter()
            .filter(|r| !merged.contains(text(&r["army"])))
            .collect();
        let no_general_after = stays
            .iter()
            .filter(|r| text(&r["commander"]).is_empty())
            .filter(|r| !s.generals.iter().any(|g| g == text(&r["army"])))
            .count();
        assert_eq!(no_general_after, 0, "{s:?}");
        // outside a group after the new groups: task armies only
        let grouped: HashSet<&str> = s.groups.iter().flatten().map(String::as_str).collect();
        let tasks_now: HashSet<&str> = s
            .kept
            .iter()
            .filter(|(_, w)| w.starts_with("no group: task army"))
            .map(|(a, _)| a.as_str())
            .collect();
        let outside: Vec<&str> = stays
            .iter()
            .filter(|r| r["army_group"].is_null())
            .map(|r| text(&r["army"]))
            .filter(|a| !grouped.contains(a))
            .collect();
        assert!(
            outside.iter().all(|a| tasks_now.contains(a)),
            "{outside:?} outside a group; kept {:?}",
            s.kept
        );
        assert!(s.groups.iter().all(|g| g.len() >= 2 && g.len() <= 5));
    }
}
