//! THE COMMAND STRUCTURE (coordinator 9, 11 Dec 2026, J3d item 5). The owner, on the J3d screen
//! of 1940.05.01: 22 armies for 173 divisions (8 would hold them at a limit of 24), 11 of six
//! divisions or fewer, 3 without a general, 15 of 22 in no army group. Armies had been made by
//! many steps (layout roles, second echelons, gathers into a new army, a temporary army per
//! lost state) and nothing folded them back.
//!
//! The owner's rule (11 Dec, through coordinator 9): few generals, no more armies than the
//! divisions need, a small army only for a named task in progress, every general under a field
//! marshal. A second echelon, a garrison role or a plan group not yet formed is a role: divisions
//! inside a line army (an order, a reserve), not an army. Worked out by [`plan_structure`] (pure)
//! and carried out one order a call by [`structure_step`]:
//! - line armies: while there are more than their divisions need at the limits, the smallest
//!   goes into a line army of its theatre (a neighbour's border its states touch) with room
//!   (on its own states first, then one in a group, then the fullest), else its divisions are
//!   spread over the theatre's armies with room; never while either holds an offensive, drawn
//!   or executing (a merge costs nothing then). A plan
//!   name of the army merged away then means the army it joined (the layout binding);
//! - task armies stay apart: an army holding a naval invasion or a paradrop order, a landing
//!   that holds its army, a volunteers force, an own-soil containment's temporary army;
//! - every army gets a general, chosen once (the merge frees the source's);
//! - every line army sits in an army group: the ungrouped ones form groups filled to the field
//!   marshal's army limit before another is made (the last keeps two armies); the field marshal
//!   step leads the new group. An army is never moved out of a group. One ungrouped army left
//!   alone needs a tool the server lacks (an existing army into an existing group).
//!
//! Every order says why; the armies kept outside the rule are listed with their reason.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};

use super::{list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;

/// The army limit of a group when the read does not show one (FIELD_MARSHAL_ARMIES_CAP).
const GROUP_LIMIT: usize = 5;
/// The division limit of an army when the read does not show one.
const ARMY_LIMIT: i64 = 24;

/// The rule's own inputs beyond the reads: the armies an operation owns (army -> operation id),
/// and the fewest divisions an army keeps a general for (`armies.min_for_general`).
#[derive(Debug, Clone)]
pub(super) struct Rule {
    pub operations: HashMap<String, String>,
    pub small: i64,
}

impl Default for Rule {
    fn default() -> Self {
        Rule {
            operations: HashMap::new(),
            small: MIN_FOR_GENERAL,
        }
    }
}

/// The fewest divisions an army is given a general for when the plan does not say
/// (`armies.min_for_general`).
const MIN_FOR_GENERAL: i64 = 3;

/// The rule's inputs from the plan and the memory: the operations' armies (a volunteers force is
/// a task, not an operation) and the plan's general floor.
pub(super) fn rule_of(state: &State, plan: &Value) -> Rule {
    Rule {
        operations: state
            .op_owned
            .iter()
            .filter(|(a, o)| !a.is_empty() && !o.starts_with("volunteers:"))
            .map(|(a, o)| (a.clone(), o.clone()))
            .collect(),
        small: plan["armies"]["min_for_general"]
            .as_i64()
            .unwrap_or(MIN_FOR_GENERAL)
            .max(1),
    }
}

/// What the structure rule orders and keeps, and the counts it leaves.
#[derive(Debug, Default)]
pub(super) struct Structure {
    /// (source, target, why)
    pub merges: Vec<(String, String, String)>,
    /// (source, target, division ids, why): a source no single army has room for, spread
    /// over the armies of its theatre that have room
    pub spreads: Vec<(String, String, Vec<String>, String)>,
    /// armies without a general after the merges
    pub generals: Vec<String>,
    /// new groups, each of 2 or more armies
    pub groups: Vec<Vec<String>>,
    /// (army, why it stays as it is)
    pub kept: Vec<(String, String)>,
    pub armies_after: usize,
    /// line armies the line divisions need at the limits
    pub needed: usize,
    pub no_group_after: Vec<String>,
}

struct Army {
    name: String,
    divisions: i64,
    ids: Vec<String>,
    limit: i64,
    group: Option<String>,
    general: bool,
    states: BTreeSet<i64>,
    /// the read shows where it stands
    located: bool,
    /// the theatres (the neighbours' borders) its states touch
    theatres: BTreeSet<usize>,
    busy: bool,
}

/// Own state -> the theatres it lies on: a theatre is a neighbour whose border the state touches
/// (own_border_states of the wars read's border rows), the neighbours one plan operation fights
/// together being one theatre (`joined`: each operation's `enemies`; France, Belgium, Holland and
/// Luxembourg are the west). Never joined by the border alone: a land border is a ring, and
/// joined it would make the Soviet and the French border one. Pure.
fn theatres(wars: &Value, joined: &[Vec<String>]) -> HashMap<i64, Vec<usize>> {
    let borders = if wars["borders"].is_array() {
        list(wars, "borders")
    } else {
        list(&wars["wars"], "borders")
    };
    let tags: Vec<&str> = borders.iter().map(|b| text(&b["neighbour_tag"])).collect();
    // the theatre of a border row: the first row whose tag shares an operation with it
    let id = |i: usize| {
        (0..=i)
            .find(|j| {
                tags[*j] == tags[i]
                    || joined
                        .iter()
                        .any(|g| g.iter().any(|t| t == tags[*j]) && g.iter().any(|t| t == tags[i]))
            })
            .unwrap_or(i)
    };
    let mut out: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, b) in borders.iter().enumerate() {
        for st in list(b, "own_border_states")
            .iter()
            .filter_map(Value::as_i64)
        {
            out.entry(st).or_default().push(id(i));
        }
    }
    out
}

/// The rule's orders for the roster `roster` and the wars read `wars` (its borders make the
/// theatres). `named`: armies a plan item names (merged like any other; the step then binds the
/// plan's name to the army it joined). `tasks`: army -> the task in progress that keeps it
/// apart. Pure.
pub(super) fn plan_structure(
    roster: &Value,
    wars: &Value,
    joined: &[Vec<String>],
    named: &HashSet<String>,
    tasks: &HashMap<String, String>,
    rule: &Rule,
) -> Structure {
    let mut tasks = tasks.clone();
    let theatre_of = theatres(wars, joined);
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
            let states: BTreeSet<i64> = r["states"]
                .as_object()
                .map(|m| m.keys().filter_map(|k| k.parse().ok()).collect())
                .unwrap_or_default();
            Army {
                divisions: r["division_count"].as_i64().unwrap_or(0),
                ids: list(r, "divisions")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                limit: r["division_limit"].as_i64().unwrap_or(ARMY_LIMIT),
                group: r["army_group"].as_str().map(str::to_string),
                general: !text(&r["commander"]).is_empty(),
                located: r["states"].is_object(),
                theatres: states
                    .iter()
                    .filter_map(|s| theatre_of.get(s))
                    .flatten()
                    .copied()
                    .collect(),
                states,
                // an offensive drawn (its planning paid) or executing: a merge would cost it
                busy: !super::plan_operation::executing_targets(roster, r).is_empty()
                    || list(r, "plan").iter().any(|o| {
                        !list(o, "offensives").is_empty()
                            || text(&o["kind"]) == "offensive"
                            // an executing order: a merge resets the planning its divisions
                            // built on it and pulls them off a moving line
                            || o["executing"] == json!(true)
                    })
                    || r["plan_executing"] == json!(true),
                name,
            }
        })
        .collect();
    let mut out = Structure::default();
    // 1. merges (the owner's rule, 11 Dec: no more armies than the divisions need): while the
    // line armies are more than their divisions need at the limits, the smallest line army that
    // holds no offensive goes into a line army of its theatre with room (one on its own states
    // first, then one in a group, then the fullest), else its divisions are spread over the
    // armies of its theatre with room; neither side holding an offensive
    // an operation's armies are its operation's to shape: neither counted nor folded here
    let line = |a: &Army| !tasks.contains_key(&a.name) && !rule.operations.contains_key(&a.name);
    let line_divisions: i64 = armies.iter().filter(|a| line(a)).map(|a| a.divisions).sum();
    out.needed = ((line_divisions + ARMY_LIMIT - 1) / ARMY_LIMIT) as usize;
    let fits = |a: &Army, b: &Army| {
        line(b)
            && !b.busy
            && b.located
            && (a.theatres.is_empty()
                || b.theatres.is_empty()
                || a.theatres.intersection(&b.theatres).next().is_some())
    };
    let mut order: Vec<usize> = (0..armies.len()).collect();
    order.sort_by_key(|i| armies[*i].divisions);
    let mut gone: HashSet<usize> = HashSet::new();
    let mut took: HashSet<usize> = HashSet::new();
    for i in order {
        let standing = (0..armies.len())
            .filter(|j| !gone.contains(j) && line(&armies[*j]))
            .count();
        // NO GENERAL ON A HANDFUL OF DIVISIONS (the owner, S1936 11 Dec 2026: "a lot of generals
        // with just 1 division assigned"): an army under `armies.min_for_general` divisions is
        // folded in whatever the count (the armies are sorted smallest first); an army the plan
        // names is its layout's to fill, folded only by the count
        if standing <= out.needed {
            if armies[i].divisions >= rule.small {
                break;
            }
            if named.contains(&armies[i].name) {
                continue;
            }
        }
        let a = &armies[i];
        if took.contains(&i) || a.divisions == 0 {
            continue;
        }
        if let Some(t) = tasks.get(&a.name) {
            out.kept.push((a.name.clone(), format!("task army: {t}")));
            continue;
        }
        if a.busy {
            out.kept.push((
                a.name.clone(),
                "holds an offensive (no merge mid-offensive)".to_string(),
            ));
            continue;
        }
        // an operation's army is its operation's to shape (its layout, its split at the limit)
        if let Some(op) = rule.operations.get(&a.name) {
            out.kept
                .push((a.name.clone(), format!("an army of the operation {op}")));
            continue;
        }
        if !a.located {
            out.kept.push((
                a.name.clone(),
                "the read does not show where it stands".to_string(),
            ));
            continue;
        }
        // an army still under the general floor after the merge is the last choice (two
        // one-division armies make one of two)
        let rank = |b: &Army| {
            (
                b.divisions + a.divisions >= rule.small,
                b.states.intersection(&a.states).next().is_some(),
                b.group.is_some(),
                b.divisions,
            )
        };
        let target = (0..armies.len())
            .filter(|j| *j != i && !gone.contains(j))
            .filter(|j| {
                fits(a, &armies[*j]) && armies[*j].divisions + a.divisions <= armies[*j].limit
            })
            .max_by_key(|j| rank(&armies[*j]));
        let (src, n, st) = (a.name.clone(), a.divisions, a.states.clone());
        let bound = if named.contains(&src) {
            "; the plan's name for it now means the army it joined"
        } else {
            ""
        };
        let Some(j) = target else {
            // no single army has room: spread over the theatre's armies with room
            let mut room: Vec<usize> = (0..armies.len())
                .filter(|j| *j != i && !gone.contains(j))
                .filter(|j| fits(a, &armies[*j]) && armies[*j].divisions < armies[*j].limit)
                .collect();
            room.sort_by_key(|j| std::cmp::Reverse(rank(&armies[*j])));
            let total: i64 = room
                .iter()
                .map(|j| armies[*j].limit - armies[*j].divisions)
                .sum();
            if total < n || a.ids.len() as i64 != n {
                out.kept.push((
                    a.name.clone(),
                    "the armies of its theatre have no room for its divisions".to_string(),
                ));
                continue;
            }
            let mut ids = a.ids.clone();
            for j in room {
                if ids.is_empty() {
                    break;
                }
                let b = &mut armies[j];
                let k = ((b.limit - b.divisions) as usize).min(ids.len());
                let part: Vec<String> = ids.drain(..k).collect();
                b.divisions += k as i64;
                out.spreads.push((
                    src.clone(),
                    b.name.clone(),
                    part,
                    format!(
                        "{k} of its {n} division(s) into {} ({} after; no single army of its theatre has room){bound}",
                        b.name, b.divisions
                    ),
                ));
                took.insert(j);
            }
            gone.insert(i);
            continue;
        };
        let b = &mut armies[j];
        let front = if b.states.intersection(&st).next().is_some() {
            "on its states"
        } else {
            "in its theatre"
        };
        out.merges.push((
            src,
            b.name.clone(),
            format!(
                "{n} division(s) into {} {front} ({} divisions after){bound}",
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
    // 2. a general for every army that stays and holds the divisions a general is for (a task
    // army whatever its size)
    out.generals = left
        .iter()
        .filter(|a| !a.general && (a.divisions >= rule.small || tasks.contains_key(&a.name)))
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
        match (tasks.get(&a.name), rule.operations.get(&a.name)) {
            (Some(t), _) => {
                out.kept
                    .push((a.name.clone(), format!("no group: task army ({t})")));
                out.no_group_after.push(a.name.clone());
            }
            // ONE OPERATION, ONE GROUP (S1936, 11 Dec 2026: this step grouped op_poland's Mitte
            // Brandenburg with four other ungrouped armies into Army Group 2 while Armee Süd stood
            // in Army Group 1: the operation's armies fought under two marshals and two fronts):
            // an operation's army is grouped by its operation's prepare, never into a theatre group
            (None, Some(op)) => {
                out.kept.push((
                    a.name.clone(),
                    format!("no theatre group: the operation {op} forms its own group"),
                ));
            }
            (None, None) => free.push(a),
        }
    }
    // a read that does not list the groups cannot say which army is outside one
    if !roster["army_groups"].is_array() {
        free.clear();
    }
    // a group a theatre, filled to the limit (the last keeps two), the largest armies first;
    // the armies a theatre leaves alone are grouped together, a last one alone joins the last
    // new group with room
    let mut by_theatre: std::collections::BTreeMap<usize, Vec<&Army>> = Default::default();
    for a in free {
        let t = a.theatres.iter().next().copied().unwrap_or(usize::MAX);
        by_theatre.entry(t).or_default().push(a);
    }
    let chunk = |mut v: Vec<&Army>, out: &mut Structure| -> Vec<String> {
        v.sort_by_key(|a| std::cmp::Reverse(a.divisions));
        let mut rest: &[&Army] = &v;
        while rest.len() >= 2 {
            let mut take = rest.len().min(limit);
            if rest.len() - take == 1 {
                take -= 1;
            }
            out.groups
                .push(rest[..take].iter().map(|a| a.name.clone()).collect());
            rest = &rest[take..];
        }
        rest.iter().map(|a| a.name.clone()).collect()
    };
    let mut alone: Vec<&Army> = Vec::new();
    for (_, v) in by_theatre {
        for n in chunk(v, &mut out) {
            if let Some(a) = left.iter().find(|a| a.name == n) {
                alone.push(a);
            }
        }
    }
    let alone = chunk(alone, &mut out);
    for a in alone {
        if let Some(g) = out.groups.iter_mut().rev().find(|g| g.len() < limit) {
            g.push(a);
            continue;
        }
        out.kept.push((
            a.clone(),
            "no group: alone, and no new group has room (an existing army into an existing group has no tool)".to_string(),
        ));
        out.no_group_after.push(a);
    }
    out
}

/// Whether `army` is the army of a layout role (a binding of `state.layout` other than its own
/// name merged away: a binding a merge made points at the army it joined).
fn layout_bound(state: &State, army: &str) -> bool {
    state.layout.values().any(|a| a == army)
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
    // roles (a second echelon, a garrison, a plan group not yet formed) are divisions inside a
    // line army, not armies (the owner, 11 Dec): they are named, never tasks
    let mut named = HashSet::new();
    let mut tasks = HashMap::new();
    for o in list(plan, "operations") {
        for f in list(o, "formations") {
            named.insert(resolve(text(&f["army"])));
        }
    }
    for g in list(plan, "army_group") {
        for h in strings(g, "armies") {
            named.insert(resolve(&h));
        }
    }
    for e in list(plan, "army_layout") {
        named.insert(resolve(text(&e["name_hint"])));
    }
    for i in list(plan, "invasions") {
        for h in strings(i, "armies") {
            named.insert(resolve(&h));
        }
    }
    let _ = roster;
    // tasks in progress: a landing that holds its army, an own-soil containment's temporary
    // army (its divisions go home when the state is ours), a volunteers force
    for (army, inv) in &state.inv_owned {
        tasks
            .entry(army.clone())
            .or_insert_with(|| format!("the landing {inv}"));
    }
    for (lost, t) in &state.oblige.temp_armies {
        tasks
            .entry(t.name.clone())
            .or_insert_with(|| format!("the containment of the lost state {lost}"));
    }
    // a volunteers force is a task until it is released home (S1936, 11 Dec 2026: Legion Condor
    // and Legion Condor II, one division each, kept two generals apart for a year after Spain's
    // war ended and their merge back was refused as over the cap)
    for v in list(plan, "volunteers") {
        let released = state
            .done
            .contains_key(&format!("volreleased:{}", text(&v["id"])));
        for f in list(&v["form"], "armies") {
            let a = resolve(text(&f["army"]));
            if !released {
                tasks
                    .entry(a.clone())
                    .or_insert_with(|| "a volunteers force".to_string());
            }
            named.insert(a);
        }
    }
    named.retain(|a| !a.is_empty());
    tasks.retain(|a, _| !a.is_empty());
    (named, tasks)
}

/// Each plan operation's enemies: the neighbours it fights together (one theatre).
pub(super) fn joined(plan: &Value) -> Vec<Vec<String>> {
    list(plan, "operations")
        .iter()
        .map(|o| strings(o, "enemies"))
        .filter(|e| e.len() > 1)
        .collect()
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
    let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
    let (named, tasks) = named_and_tasks(state, plan, &roster);
    let s = plan_structure(
        &roster,
        &wars,
        &joined(plan),
        &named,
        &tasks,
        &rule_of(state, plan),
    );
    let kept: Vec<String> = s.kept.iter().map(|(a, w)| format!("{a}: {w}")).collect();
    super::plan_military::set_note(
        state,
        "structure",
        format!(
            "{} armies -> {} ({} line armies needed); kept: {}",
            list(&roster, "armies").len(),
            s.armies_after,
            s.needed,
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
        // NEVER A LAYOUT ARMY MERGED AWAY (S1936, 11 Dec 2026: the layout carved Armee Nord and
        // Armee West Nord out of Armee Süd, each got a general and a name, and the structure step
        // merged each straight back, again and again): an army bound to a layout role is the
        // plan's, the layout re-forms it, so it is never a merge's source
        if layout_bound(state, src) {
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
        if ok {
            // the plan's names of the army merged away now mean the army it joined
            for v in state.layout.values_mut() {
                if v == src {
                    *v = tgt.clone();
                }
            }
            state.layout.insert(src.clone(), tgt.clone());
        }
        return Ok(Some(format!(
            "structure: {src} merged into {tgt} ({why}): {ok} {res}"
        )));
    }
    for (src, tgt, ids, why) in &s.spreads {
        let k = format!("spread:{src}:{tgt}");
        if state.skipped(now, "structure", &k) {
            continue;
        }
        state.skip(now, "structure", &k, DAY);
        let (ok, res) = state.act(
            tools,
            lease,
            "hoi4_army_detach",
            json!({"army": src, "divisions": ids, "into": tgt}),
            "st",
        )?;
        if ok && !named.is_empty() && named.contains(src) {
            state.layout.insert(src.clone(), tgt.clone());
        }
        return Ok(Some(format!("structure: {src} spread: {why}: {ok} {res}")));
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
    // no regroup at war: groups are formed in peace (a quiet moment), merges at war only
    // between armies that execute nothing
    let groups: &[Vec<String>] = if state.war_active { &[] } else { &s.groups };
    for g in groups {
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

    /// J3d item 5, the owner's rule (on the 1940.05.01 screen: 22 armies for 173 divisions, 3
    /// without a general, 15 outside a group): from the recorded armies read, the plan's army
    /// items and the run's layout bindings, after the rule's orders the armies are no more than
    /// the line divisions need at the limits plus the task armies in progress (the landing
    /// orders), none is without a general, and no line army is outside a group.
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
        let s = plan_structure(
            roster,
            &fx["hoi4_wars"],
            &joined(&fx["plan"]),
            &named,
            &tasks,
            &Rule::default(),
        );
        let before = list(roster, "armies");
        assert_eq!(before.len(), 22);
        assert_eq!(
            before
                .iter()
                .filter(|r| text(&r["commander"]).is_empty())
                .count(),
            3
        );
        let task_armies: Vec<&str> = s
            .kept
            .iter()
            .filter(|(_, w)| w.starts_with("task army"))
            .map(|(a, _)| a.as_str())
            .collect();
        // the landing orders of the read (the Oslo landing's Army 5, Army 7) are the only tasks
        assert!(
            task_armies.iter().all(|a| ["Army 5", "Army 7"].contains(a)),
            "{task_armies:?}"
        );
        assert_eq!(s.needed, 8, "{s:?}");
        assert!(
            s.armies_after <= s.needed + 2,
            "{} armies after: {s:?}",
            s.armies_after
        );
        let merged: HashSet<&str> = s
            .merges
            .iter()
            .map(|(a, _, _)| a.as_str())
            .chain(s.spreads.iter().map(|(a, _, _, _)| a.as_str()))
            .collect();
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
        let grouped: HashSet<&str> = s.groups.iter().flatten().map(String::as_str).collect();
        let line_outside: Vec<&str> = stays
            .iter()
            .filter(|r| r["army_group"].is_null())
            .map(|r| text(&r["army"]))
            .filter(|a| !grouped.contains(a) && !task_armies.contains(a))
            .collect();
        // the one exception is the tool gap: Armee Nord, alone on the Soviet border, would go
        // into an existing group (Army Group 1 or 2 keeps one army after the merges) with a
        // tool the server does not have; it is said so, never left silently
        let gap: Vec<&str> = s
            .kept
            .iter()
            .filter(|(_, w)| w.contains("has no tool"))
            .map(|(a, _)| a.as_str())
            .collect();
        assert_eq!(line_outside, gap, "{s:?}");
        assert!(gap.len() <= 1, "{gap:?}");
        assert!(s.groups.iter().all(|g| g.len() >= 2 && g.len() <= 5));
    }

    /// S1936 (Stream 2, 11 Dec 2026), the read of 1940.05.03: op_poland's armies (Armee Süd 46 in
    /// Army Group 1, Mitte Brandenburg and Panzergruppe Ost outside any group) and the two
    /// Spanish volunteer armies of one division each, released home in 1939 and still led by two
    /// generals. The step grouped Mitte Brandenburg into a theatre group with four other armies
    /// (Army Group 2), so op_poland fought under two marshals, and it never folded the
    /// one-division armies. The rule now leaves an operation's armies to its operation's group,
    /// folds every army under the general floor, and gives no general to one.
    #[test]
    fn s1936_an_operations_armies_stay_out_of_theatre_groups_and_no_general_leads_one_division() {
        let fx: Value = serde_json::from_str(include_str!(
            "../tests/replay/live-s1936/structure_reads.json"
        ))
        .unwrap();
        let roster = &fx["hoi4_armies"];
        let mut state = State::default();
        for (k, v) in fx["layout"].as_object().unwrap() {
            state.layout.insert(k.clone(), text(v).to_string());
        }
        for (k, v) in fx["op_owned"].as_object().unwrap() {
            state.op_owned.insert(k.clone(), text(v).to_string());
        }
        for k in fx["done"].as_array().unwrap() {
            state.done.insert(text(k).to_string(), 0);
        }
        let plan = &fx["plan"];
        let (named, tasks) = named_and_tasks(&state, plan, roster);
        let s = plan_structure(
            roster,
            &fx["hoi4_wars"],
            &joined(plan),
            &named,
            &tasks,
            &rule_of(&state, plan),
        );
        // no theatre group takes an operation's army
        for g in &s.groups {
            for a in g {
                assert!(
                    !["Mitte Brandenburg", "Armee Süd", "Panzergruppe Ost"].contains(&a.as_str()),
                    "{a} grouped by theatre: {s:?}"
                );
            }
        }
        assert!(
            s.kept
                .iter()
                .any(|(a, w)| a == "Mitte Brandenburg" && w.contains("op_poland")),
            "{s:?}"
        );
        // the released volunteers are no task: both one-division armies are folded in
        let folded: HashSet<&str> = s
            .merges
            .iter()
            .map(|(a, _, _)| a.as_str())
            .chain(s.spreads.iter().map(|(a, _, _, _)| a.as_str()))
            .collect();
        for a in ["Legion Condor", "Legion Condor II"] {
            assert!(folded.contains(a), "{a} not folded: {s:?}");
        }
        // no general is given to an army under the floor
        let small: HashSet<&str> = list(roster, "armies")
            .iter()
            .filter(|r| r["division_count"].as_i64().unwrap_or(0) < 3)
            .map(|r| text(&r["army"]))
            .collect();
        assert!(
            s.generals.iter().all(|g| !small.contains(g.as_str())),
            "{s:?}"
        );
        // before: the volunteers counted as a task for good and the operations' armies as free
        let before = State {
            layout: state.layout.clone(),
            ..Default::default()
        };
        let (named0, tasks0) = named_and_tasks(&before, plan, roster);
        let old = plan_structure(
            roster,
            &fx["hoi4_wars"],
            &joined(plan),
            &named0,
            &tasks0,
            &Rule {
                operations: HashMap::new(),
                small: 1,
            },
        );
        assert!(
            old.groups
                .iter()
                .flatten()
                .any(|a| a == "Mitte Brandenburg"),
            "the recorded fault: {old:?}"
        );
    }
}
