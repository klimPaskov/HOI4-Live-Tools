//! THE MOBILE ARMY OF THE OPERATION ON THE MAIN AXIS ("Attack width": attacks are
//! army-level, armour massed on the best stretch; the group front only holds). Five recorded wars
//! had no axis at war and the fast divisions spread over the whole front under one group arrow;
//! a later war massed twelve fast divisions in an army of the group covering another border
//! (chosen there because one of its armies had stood on the axis state once): it never got a
//! front or an arrow of its own and ended the war on the wrong border.
//!
//! The mobile army is chosen only among the armies of the operation that attacks the main axis's
//! enemy: the armies of its group plans that do not cover another border, the armies its axes
//! name, and the armies in no group plan whose own divisions stand mostly on its attacking side.
//! Of these, the one holding most fast divisions (by the division's role, `World::role`; a role
//! not read never counts as fast) is the mobile army; one whose own offensive already reads
//! (`kept`) stays it while it is still of the operation. Ready fast divisions (out of battle) come
//! into it from every other army that does not attack for another operation, wherever it stands:
//! - an army of the same operation keeps a division on each state it stands on (its front held);
//! - any other army (a cover, an army in no group) gives a division only while the divisions left
//!   on the state it stands on still reach that state's hold need, as the allocation computed it
//!   (the hold quotas of the segments on that state); a border state whose segment has no quota
//!   row has an UNKNOWN need and nothing leaves it (named in the row);
//! - a division the allocation claims for another operation stays.
//!
//! Every line division of the mobile army out of battle goes out to the other armies of the
//! operation with room (concentration: the mobile army is the fast divisions only). Returns the plan and its row; the structure pass turns it into Detach
//! orders (the emit guard passes a detach that has the mobile army at one end).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::alloc::{Allocation, Side, Task};
use super::front::FrontModel;
use super::lines::GroupPlan;
use super::ops::{Kind, Operation};
use super::world::{Army, StateId, World};

/// One operation's mobile army and the divisions to move.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MobilePlan {
    /// the mobile army's group ("" for an army in no group)
    pub group: String,
    pub army: String,
    /// the operation attacking on the main axis
    pub op: String,
    /// (from army, divisions) fast divisions into the mobile army
    pub into: Vec<(String, Vec<String>)>,
    /// (into army, divisions) line divisions out of the mobile army to make room
    pub out: Vec<(String, Vec<String>)>,
}

/// What the choice reads besides the world: the front model, the group plans, the operations,
/// the allocation (hold quotas, claims, the main axis) and the mobile armies whose own offensive
/// reads.
pub struct Inputs<'a> {
    pub m: &'a FrontModel,
    pub plans: &'a [GroupPlan],
    pub ops: &'a [Operation],
    pub alloc: Option<&'a Allocation>,
    pub kept: &'a BTreeSet<String>,
}

/// The hold need of each own border state: the allocation's hold quotas of the segments on it;
/// None (UNKNOWN) where a segment on it has no quota row. A state on no segment needs none.
fn hold_need(m: &FrontModel, al: &Allocation) -> BTreeMap<StateId, Option<usize>> {
    let mut out: BTreeMap<StateId, Option<usize>> = BTreeMap::new();
    for g in &m.segments {
        let q = al.quota.get(&g.key).map(|q| q.0);
        let e = out.entry(g.own_state).or_insert(Some(0));
        *e = match (*e, q) {
            (Some(x), Some(y)) => Some(x + y),
            _ => None,
        };
    }
    out
}

/// The plan for the operation attacking on the allocation's main axis; with its decision row.
pub fn plan(w: &World, x: &Inputs<'_>) -> (Vec<MobilePlan>, Vec<Value>) {
    let mut rows = Vec::new();
    let Some(seg) = x
        .alloc
        .and_then(|al| al.armour_axis.as_ref())
        .and_then(|k| x.m.by_key.get(k))
        .map(|i| &x.m.segments[*i])
    else {
        return (Vec::new(), rows);
    };
    let axis = seg.own_state;
    let Some(op) = x
        .ops
        .iter()
        .filter(|o| o.owns() && o.kind == Kind::Land && o.enemies.contains(&seg.tag))
        .min_by(|a, b| a.id.cmp(&b.id))
    else {
        rows.push(json!({"kind": "mobile_army", "axis": seg.key, "axis_state": axis, "axis_enemy": seg.tag, "chosen": null,
            "reason": "no operation attacks the main axis's enemy: no mobile army"}));
        return (Vec::new(), rows);
    };
    let sides = super::alloc::state_sides(x.m, &op.enemies.iter().cloned().collect());
    let in_plan = |a: &str| x.plans.iter().find(|p| p.armies.contains(a));
    let of_op = |a: &Army| -> Option<&'static str> {
        match in_plan(&a.name) {
            Some(p) if p.op == op.id && !p.covers.contains(&a.name) => Some("group plan"),
            Some(_) => None,
            None if op.armies().contains(&a.name) => Some("axis"),
            None if super::alloc::army_side(w, a, &sides) == Side::Attack => Some("attacking side"),
            None => None,
        }
    };
    // armies attacking for another operation: their group plan's (not a cover of it), its axes',
    // or another operation's mobile army whose own offensive reads
    let other_op = |a: &Army| -> bool {
        in_plan(&a.name).is_some_and(|p| p.op != op.id && !p.covers.contains(&a.name))
            || x.ops
                .iter()
                .any(|o| o.id != op.id && o.owns() && o.armies().contains(&a.name))
            || (x.kept.contains(&a.name) && of_op(a).is_none())
    };
    let armies: Vec<&Army> = w.armies.iter().filter(|a| !a.divs.is_empty()).collect();
    let fast_of = |a: &Army| a.divs.iter().filter(|i| w.role(**i).fast()).count();
    let cands: Vec<(&Army, &'static str)> = armies
        .iter()
        .filter_map(|a| of_op(a).map(|why| (*a, why)))
        .collect();
    let cand_rows: Vec<Value> = cands
        .iter()
        .map(|(a, why)| {
            json!({"army": a.name, "group": a.group, "fast": fast_of(a), "divisions": a.divs.len(),
        "on_axis": a.states.contains_key(&axis), "of_operation_by": why})
        })
        .collect();
    let unknown: usize = armies
        .iter()
        .flat_map(|a| a.divs.iter())
        .filter(|i| matches!(w.role(**i), super::world::Role::Unknown))
        .count();
    let kept = cands
        .iter()
        .map(|c| c.0)
        .filter(|a| x.kept.contains(&a.name))
        .min_by(|a, b| a.name.cmp(&b.name));
    let room_of = |a: &Army| (a.limit as usize).saturating_sub(a.divs.len());
    let best = cands
        .iter()
        .map(|c| c.0)
        .filter(|a| fast_of(a) > 0)
        .max_by(|a, b| {
            (
                fast_of(a),
                a.states.contains_key(&axis),
                room_of(a),
                std::cmp::Reverse(&a.name),
            )
                .cmp(&(
                    fast_of(b),
                    b.states.contains_key(&axis),
                    room_of(b),
                    std::cmp::Reverse(&b.name),
                ))
        });
    let Some(mob) = kept.or(best) else {
        rows.push(json!({"kind": "mobile_army", "operation": op.id, "axis": seg.key, "axis_state": axis, "chosen": null, "candidates": cand_rows,
            "unknown_roles": unknown, "reason": "no army of the operation on the main axis holds a fast division: no mobile army (a role not read counts as not fast)"}));
        return (Vec::new(), rows);
    };
    let need = x.alloc.map(|al| hold_need(x.m, al)).unwrap_or_default();
    let claimed_elsewhere = |id: &str| {
        x.alloc
            .and_then(|al| al.task.get(id))
            .is_some_and(|t| matches!(t, Task::Op(o, _) if *o != op.id))
    };
    // our divisions standing on each state (every army), less those this plan takes away
    let mut standing: BTreeMap<StateId, usize> = BTreeMap::new();
    for d in w.divs.iter().filter(|d| d.army.is_some()) {
        if let Some(s) = d.state {
            *standing.entry(s).or_default() += 1;
        }
    }
    let limit = mob.limit as usize;
    let mut size = mob.divs.len();
    let mut p = MobilePlan {
        group: mob.group.clone().unwrap_or_default(),
        army: mob.name.clone(),
        op: op.id.clone(),
        ..Default::default()
    };
    let mut line_out: Vec<usize> = mob
        .divs
        .iter()
        .copied()
        .filter(|i| !w.role(*i).fast() && !w.divs[*i].in_combat)
        .collect();
    let mut room: Vec<(String, usize)> = cands
        .iter()
        .map(|c| c.0)
        .filter(|a| a.name != mob.name)
        .map(|a| (a.name.clone(), room_of(a)))
        .collect();
    let mut held: Vec<Value> = Vec::new();
    let mut hold_unknown: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    // the operation's own armies give first, then the others by most fast divisions
    let mut sources: Vec<&Army> = armies
        .iter()
        .copied()
        .filter(|a| a.name != mob.name)
        .collect();
    sources.sort_by_key(|a| {
        (
            of_op(a).is_none(),
            std::cmp::Reverse(fast_of(a)),
            a.name.clone(),
        )
    });
    'src: for a in sources {
        if fast_of(a) == 0 {
            continue;
        }
        if other_op(a) {
            skipped.push(
                json!({"army": a.name, "fast": fast_of(a), "why": "attacks for another operation"}),
            );
            continue;
        }
        let same_op = of_op(a).is_some();
        // a division stays on each state the army stands on (its front stays held)
        let mut left: BTreeMap<StateId, usize> =
            a.states.iter().map(|(s, k)| (*s, *k as usize)).collect();
        let mut moved = Vec::new();
        for i in a
            .divs
            .iter()
            .copied()
            .filter(|i| w.role(*i).fast() && !w.divs[*i].in_combat)
        {
            let d = &w.divs[i];
            if claimed_elsewhere(&d.id) {
                continue;
            }
            if let Some(s) = d.state {
                if left.get(&s).is_some_and(|k| *k <= 1) {
                    continue;
                }
                if !same_op {
                    let Some(n) = need.get(&s).copied().unwrap_or(Some(0)) else {
                        // a border state whose hold need the allocation did not give: UNKNOWN, it stays
                        hold_unknown.push(json!({"army": a.name, "division": d.id, "state": s}));
                        continue;
                    };
                    let st = standing.get(&s).copied().unwrap_or(0);
                    if st <= n {
                        held.push(json!({"army": a.name, "division": d.id, "state": s, "standing": st, "hold_need": n}));
                        continue;
                    }
                }
            }
            if size >= limit {
                // room by a line division out into an army of the operation with room
                let Some(l) = line_out.pop() else { break 'src };
                if !shed(w, l, &mut room, &mut p.out) {
                    break 'src;
                }
                size -= 1;
            }
            if let Some(s) = d.state {
                left.entry(s).and_modify(|k| *k = k.saturating_sub(1));
                standing.entry(s).and_modify(|k| *k = k.saturating_sub(1));
            }
            moved.push(d.id.clone());
            size += 1;
        }
        if !moved.is_empty() {
            p.into.push((a.name.clone(), moved));
        }
    }
    // CONCENTRATION (a war bed: the mobile army held 19 line divisions beside its 10 fast ones the
    // whole war, so its arrow ran broad at the infantry's pace and no fast division was ever free
    // for a direct order): every line division of the mobile army out of battle goes out to the
    // operation's armies with room, the one standing on its state first; the infantry armies hold
    // and open the gap, the mobile army is the fast divisions only. A line division no army has
    // room for stays (named in the row).
    let mut line_kept: Vec<String> = Vec::new();
    while let Some(l) = line_out.pop() {
        if !shed(w, l, &mut room, &mut p.out) {
            line_kept.push(w.divs[l].id.clone());
        }
    }
    let unknown_inputs: Vec<&str> = if hold_unknown.is_empty() {
        vec![]
    } else {
        vec!["hold_need (a border segment with no allocation quota)"]
    };
    rows.push(json!({"kind": "mobile_army", "operation": op.id, "axis": seg.key, "axis_state": axis, "axis_enemy": seg.tag,
        "chosen": mob.name, "group": mob.group, "kept": kept.is_some(), "fast_in_it": fast_of(mob), "limit": limit, "candidates": cand_rows,
        "into": p.into, "out": p.out, "line_kept_no_room": line_kept, "line_in_battle": mob.divs.iter().filter(|i| !w.role(**i).fast() && w.divs[**i].in_combat).count(), "held_for_hold_need": held, "hold_unknown": hold_unknown, "skipped": skipped,
        "unknown": unknown_inputs, "unknown_roles": unknown,
        "reason": if kept.is_some() { "the operation's mobile army whose own offensive reads stays it: ready fast divisions go into it from every army not attacking elsewhere, as far as each state's hold need allows" }
            else { "the operation's army with most fast divisions on the main axis is its mobile army: ready fast divisions go into it from every army not attacking elsewhere, as far as each state's hold need allows" }}));
    (vec![p], rows)
}

/// One line division `l` of the mobile army out to an army of the operation with room: the one
/// standing on its state first, else the first with room. False when no army has room.
fn shed(
    w: &World,
    l: usize,
    room: &mut [(String, usize)],
    out: &mut Vec<(String, Vec<String>)>,
) -> bool {
    let here = w.divs[l].state;
    let on_state = |r: &(String, usize)| {
        here.is_some_and(|s| {
            w.army_index
                .get(&r.0)
                .is_some_and(|i| w.armies[*i].states.contains_key(&s))
        })
    };
    // the army with most room (fewest orders: one structure order per army a pass)
    let most = |f: &dyn Fn(&(String, usize)) -> bool| {
        room.iter()
            .enumerate()
            .filter(|(_, r)| r.1 > 0 && f(r))
            .max_by_key(|(k, r)| (r.1, std::cmp::Reverse(*k)))
            .map(|(k, _)| k)
    };
    let pick = most(&on_state).or_else(|| most(&|_| true));
    let Some(k) = pick else { return false };
    room[k].1 -= 1;
    let to = room[k].0.clone();
    match out.iter_mut().find(|o| o.0 == to) {
        Some(o) => o.1.push(w.divs[l].id.clone()),
        None => out.push((to, vec![w.divs[l].id.clone()])),
    }
    true
}

/// The cause of a shed (a detach out of the mobile army): it names the divisions, so the ledger
/// (which keys a detach by its two armies) sends each later shed to the same army as a new order.
pub fn shed_cause(army: &str, to: &str, divisions: &[String]) -> String {
    format!(
        "mobile army {army} sheds its line divisions to {to}: {}",
        divisions.join(",")
    )
}

/// The operation's main axis for the `units:operation` row (`main_axis`, read by the air lane for
/// its close support): the enemy states across the allocation's main-axis stretch, when that
/// stretch faces one of the operation's enemies; empty otherwise (no axis, or another war's).
pub fn op_main_axis(
    m: &super::front::FrontModel,
    axis: Option<&String>,
    enemies: &[String],
) -> Vec<StateId> {
    axis.and_then(|k| m.by_key.get(k))
        .map(|i| &m.segments[*i])
        .filter(|s| enemies.contains(&s.tag))
        .map(|s| s.enemy_states.clone())
        .unwrap_or_default()
}

/// THE CLOSING ARM OF AN OPERATION IS ITS MOBILE ARMY (owner decision: the mobile army is the
/// single owner of the fast divisions, one execution path per formation; two live wars: the
/// pocket code took the mobile army's arrow divisions off one by one, 11 of 17 in one hour, and
/// with the closing-arm code joined the army gathered 8 fast divisions, none in enemy land, and
/// the pocket was given up). The operation's closing step asks this call which army closes for
/// it, with which divisions and from which stretch, and orders that army (its arrow to the neck),
/// never its divisions one by one. None: no mobile army stands on the operation's attacking side.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosingArm {
    pub army: String,
    /// every division of the arm (its fast ones first): the closing step moves none of them itself
    pub divisions: Vec<String>,
    pub fast: usize,
    /// the stretch (front segment key) most of its divisions stand on; None unread
    pub stretch: Option<String>,
    /// the states its own offensive aims at as read (empty: no arrow read)
    pub arrow: Vec<StateId>,
}

pub fn closing_arm(
    w: &World,
    m: &FrontModel,
    mobile: &BTreeSet<String>,
    enemies: &[String],
) -> Option<ClosingArm> {
    let sides = super::alloc::state_sides(m, &enemies.iter().cloned().collect());
    let a = w
        .armies
        .iter()
        .filter(|a| {
            mobile.contains(&a.name)
                && !a.divs.is_empty()
                && super::alloc::army_side(w, a, &sides) == Side::Attack
        })
        .max_by(|x, y| {
            let fast = |a: &Army| a.divs.iter().filter(|i| w.divs[**i].role.fast()).count();
            fast(x).cmp(&fast(y)).then(y.name.cmp(&x.name))
        })?;
    let mut divs: Vec<usize> = a.divs.clone();
    divs.sort_by_key(|i| (!w.divs[*i].role.fast(), w.divs[*i].id.clone()));
    let mut on: BTreeMap<&str, usize> = BTreeMap::new();
    for i in &a.divs {
        if let Some(g) = m.div_segment.get(i).and_then(|g| m.segments.get(*g)) {
            *on.entry(g.key.as_str()).or_default() += 1;
        }
    }
    let stretch = on
        .iter()
        .max_by(|x, y| x.1.cmp(y.1).then(y.0.cmp(x.0)))
        .map(|x| x.0.to_string());
    let arrow = a
        .orders
        .iter()
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .filter(|o| o.kind == "offensive")
        .flat_map(|o| o.states.iter().copied())
        .collect();
    Some(ClosingArm {
        army: a.name.clone(),
        fast: divs.iter().filter(|i| w.divs[**i].role.fast()).count(),
        divisions: divs.iter().map(|i| w.divs[*i].id.clone()).collect(),
        stretch,
        arrow,
    })
}

#[cfg(test)]
mod tests {
    use super::super::world::{Div, Group, Role};
    use super::*;

    fn seg(m: &FrontModel, key: &str, own: StateId, tag: &str) -> super::super::front::Segment {
        let mut g = m.segments[0].clone();
        g.key = key.into();
        g.own_state = own;
        g.tag = tag.into();
        g.relation = super::super::front::Relation::War;
        g
    }

    /// A front model of the given segments (key, own state, enemy) and an allocation whose main
    /// axis is the first, with hold quotas (key, hold).
    fn model(segs: &[(&str, StateId, &str)], holds: &[(&str, usize)]) -> (FrontModel, Allocation) {
        let base = FrontModel::build(
            &super::super::synth::line(2, 10, 3.0),
            &Default::default(),
            &Default::default(),
            &super::super::odds::GroundRules::vanilla(),
        );
        let mut m = FrontModel::default();
        for (i, (k, own, tag)) in segs.iter().enumerate() {
            m.segments.push(seg(&base, k, *own, tag));
            m.by_key.insert(k.to_string(), i);
        }
        let al = Allocation {
            armour_axis: Some(segs[0].0.to_string()),
            quota: holds
                .iter()
                .map(|(k, h)| (k.to_string(), (*h, 0)))
                .collect(),
            ..Default::default()
        };
        (m, al)
    }

    /// Armies (name, group, limit, divisions (role, state, in battle)) into a world.
    type ArmySpec<'a> = (&'a str, Option<&'a str>, u32, Vec<(Role, StateId, bool)>);
    fn world(spec: &[ArmySpec]) -> World {
        let mut w = World {
            player: Some("GER".into()),
            ..Default::default()
        };
        for (n, (name, group, limit, divs)) in spec.iter().enumerate() {
            let mut a = Army {
                name: name.to_string(),
                group: group.map(str::to_string),
                limit: *limit,
                ..Default::default()
            };
            for (role, st, fight) in divs {
                let i = w.divs.len();
                w.divs.push(Div {
                    id: format!("{name}/{i}"),
                    army: Some(name.to_string()),
                    state: Some(*st),
                    in_combat: *fight,
                    read: true,
                    role: *role,
                    ..Default::default()
                });
                a.divs.push(i);
                *a.states.entry(*st).or_default() += 1;
            }
            w.armies.push(a);
            w.army_index.insert(name.to_string(), n);
        }
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, group, _, _) in spec {
            if let Some(g) = group {
                groups
                    .entry(g.to_string())
                    .or_default()
                    .push(name.to_string());
            }
        }
        w.groups = groups
            .into_iter()
            .map(|(g, armies)| Group {
                name: g,
                armies,
                ..Default::default()
            })
            .collect();
        w
    }

    fn op(id: &str, enemy: &str) -> Operation {
        let mut o = Operation::new(id, vec![enemy.to_string()], vec![], 0);
        o.due = true;
        o
    }

    fn gplan(op: &str, group: &str, armies: &[&str], covers: &[&str]) -> GroupPlan {
        GroupPlan {
            op: op.into(),
            group: group.into(),
            enemies: vec![],
            armies: armies.iter().map(|a| a.to_string()).collect(),
            border: BTreeSet::new(),
            objective: None,
            deadline: None,
            ahead: false,
            covers: covers.iter().map(|a| a.to_string()).collect(),
            execute_ahead: None,
        }
    }

    /// THE RECORDED POLISH WAR (the first game of the mobile army): the fast divisions sat in an
    /// army of the group covering France (states 42, 978), which had once stood on the axis state,
    /// and the mobile army was formed there; it never got a front of its own. The mobile army is
    /// now an army of the operation attacking Poland (its group plan's, or one in no group on the
    /// attacking side), and the cover's fast divisions come to it only as far as France's hold
    /// need, as the allocation gives it, allows; a fast division in battle stays.
    #[test]
    fn the_mobile_army_is_the_attacking_operations_and_a_cover_gives_only_above_its_hold_need() {
        use Role::{Armour, Line, Motorised};
        let w = world(&[
            (
                "Army 2",
                None,
                6,
                vec![
                    (Armour, 66, false),
                    (Line, 66, false),
                    (Line, 66, false),
                    (Line, 66, false),
                ],
            ),
            (
                "Army 6",
                Some("AG2"),
                6,
                vec![(Line, 66, false), (Line, 66, false)],
            ),
            (
                "Army 7",
                Some("AG2"),
                6,
                vec![(Motorised, 66, false), (Line, 66, false)],
            ),
            (
                "Army 3",
                Some("AG1"),
                12,
                vec![
                    (Armour, 42, false),
                    (Armour, 42, false),
                    (Armour, 42, false),
                    (Armour, 42, false),
                    (Armour, 42, true),
                    (Line, 42, false),
                ],
            ),
            (
                "Army 1",
                Some("AG1"),
                12,
                vec![
                    (Line, 42, false),
                    (Line, 42, false),
                    (Line, 42, false),
                    (Line, 42, false),
                    (Line, 978, false),
                ],
            ),
        ]);
        let (m, al) = model(
            &[
                ("POL66", 66, "POL"),
                ("FRA42", 42, "FRA"),
                ("FRA978", 978, "FRA"),
            ],
            &[("POL66", 2), ("FRA42", 8), ("FRA978", 1)],
        );
        let ops = vec![op("computed:POL", "POL")];
        let plans = vec![gplan("computed:POL", "AG2", &["Army 6", "Army 7"], &[])];
        let kept = BTreeSet::new();
        let x = Inputs {
            m: &m,
            plans: &plans,
            ops: &ops,
            alloc: Some(&al),
            kept: &kept,
        };
        let (p, rows) = plan(&w, &x);
        assert_eq!(p.len(), 1, "{rows:?}");
        let p = &p[0];
        assert_eq!(p.op, "computed:POL");
        assert_eq!(p.army, "Army 7", "tied on fast divisions and the axis: the army with room (never the cover's Army 3): {rows:?}");
        assert_eq!(
            rows[0]["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["army"] == "Army 3")
                .count(),
            0,
            "the cover is no candidate"
        );
        // 42 stands 10 (Army 3: 6, Army 1: 4), its hold need is 8: two fast divisions leave
        let from3: Vec<&String> = p
            .into
            .iter()
            .filter(|(f, _)| f == "Army 3")
            .flat_map(|(_, d)| d)
            .collect();
        assert_eq!(
            from3.len(),
            2,
            "{:?} {}",
            p.into,
            rows[0]["held_for_hold_need"]
        );
        assert!(
            p.into.iter().any(|(f, d)| f == "Army 2" && d.len() == 1),
            "the operation's own army gives its armour: {:?}",
            p.into
        );
        assert!(!rows[0]["held_for_hold_need"].as_array().unwrap().is_empty());
        // a France with a hold need of all it stands: nothing leaves the cover
        let (_, al2) = model(
            &[
                ("POL66", 66, "POL"),
                ("FRA42", 42, "FRA"),
                ("FRA978", 978, "FRA"),
            ],
            &[("POL66", 2), ("FRA42", 10), ("FRA978", 1)],
        );
        let (p2, _) = plan(
            &w,
            &Inputs {
                alloc: Some(&al2),
                ..x
            },
        );
        assert!(
            p2[0].into.iter().all(|(f, _)| f != "Army 3"),
            "{:?}",
            p2[0].into
        );
        // a France segment with no quota row: its need is UNKNOWN, nothing leaves, the row names it
        let (_, al3) = model(
            &[
                ("POL66", 66, "POL"),
                ("FRA42", 42, "FRA"),
                ("FRA978", 978, "FRA"),
            ],
            &[("POL66", 2), ("FRA978", 1)],
        );
        let (p3, r3) = plan(
            &w,
            &Inputs {
                alloc: Some(&al3),
                ..x
            },
        );
        assert!(p3[0].into.iter().all(|(f, _)| f != "Army 3"));
        assert!(
            !r3[0]["hold_unknown"].as_array().unwrap().is_empty()
                && !r3[0]["unknown"].as_array().unwrap().is_empty()
        );
        // an army attacking for another operation gives nothing
        let ops2 = vec![op("computed:POL", "POL"), op("computed:FRA", "FRA")];
        let plans2 = vec![
            gplan("computed:POL", "AG2", &["Army 6", "Army 7"], &[]),
            gplan("computed:FRA", "AG1", &["Army 1", "Army 3"], &[]),
        ];
        let (p4, r4) = plan(
            &w,
            &Inputs {
                ops: &ops2,
                plans: &plans2,
                ..x
            },
        );
        assert!(p4[0].into.iter().all(|(f, _)| f != "Army 3"), "{r4:?}");
        // the cover named in the operation's own group plan is no candidate either
        let plans3 = vec![
            gplan("computed:POL", "AG2", &["Army 6", "Army 7"], &[]),
            gplan(
                "computed:POL",
                "AG1",
                &["Army 1", "Army 3"],
                &["Army 1", "Army 3"],
            ),
        ];
        let (p5, _) = plan(
            &w,
            &Inputs {
                plans: &plans3,
                ..x
            },
        );
        assert_ne!(p5[0].army, "Army 3");
        // no operation against the axis's enemy: no mobile army, a row says why
        let ops3 = vec![op("computed:CZE", "CZE")];
        let (p6, r6) = plan(&w, &Inputs { ops: &ops3, ..x });
        assert!(p6.is_empty() && r6[0]["chosen"].is_null());
    }

    /// A RUNNING ATTACK IS NOT REDRAWN BECAUSE THE AXIS MOVED: the operation's mobile army whose
    /// own offensive reads (`kept`) stays its mobile army although another army of the operation
    /// now holds more fast divisions; those come into it instead.
    #[test]
    fn a_mobile_army_whose_offensive_reads_stays_the_operations_mobile_army() {
        use Role::{Armour, Line};
        let w = world(&[
            ("A", None, 6, vec![(Armour, 66, false), (Line, 66, false)]),
            (
                "B",
                None,
                6,
                vec![
                    (Armour, 66, false),
                    (Armour, 66, false),
                    (Armour, 66, false),
                    (Line, 66, false),
                ],
            ),
        ]);
        let (m, al) = model(&[("POL66", 66, "POL")], &[("POL66", 1)]);
        let ops = vec![op("computed:POL", "POL")];
        let none = BTreeSet::new();
        let (p, _) = plan(
            &w,
            &Inputs {
                m: &m,
                plans: &[],
                ops: &ops,
                alloc: Some(&al),
                kept: &none,
            },
        );
        assert_eq!(p[0].army, "B");
        let kept: BTreeSet<String> = ["A".to_string()].into_iter().collect();
        let (p, rows) = plan(
            &w,
            &Inputs {
                m: &m,
                plans: &[],
                ops: &ops,
                alloc: Some(&al),
                kept: &kept,
            },
        );
        assert_eq!(p[0].army, "A", "{rows:?}");
        assert_eq!(rows[0]["kept"], json!(true));
        assert_eq!(
            p[0].into,
            vec![(
                "B".to_string(),
                vec!["B/2".to_string(), "B/3".to_string(), "B/4".to_string()]
            )]
        );
    }

    /// The western bed: an army group of three armies of the operation on the main axis, its fast
    /// divisions spread over all three. The army with most of them is the mobile army; the others'
    /// ready fast divisions go into it, its line divisions go out to keep it under its limit; a
    /// fast division in battle stays; an unread role is not fast.
    #[test]
    fn a_groups_ready_fast_divisions_gather_in_one_army_on_the_main_axis() {
        use Role::{Armour, Line, Motorised, Unknown};
        let mut w = world(&[
            (
                "A",
                Some("G"),
                6,
                vec![
                    (Armour, 7, false),
                    (Armour, 7, false),
                    (Motorised, 7, false),
                    (Line, 7, false),
                    (Line, 7, false),
                    (Line, 7, false),
                ],
            ),
            (
                "B",
                Some("G"),
                6,
                vec![
                    (Armour, 7, false),
                    (Armour, 7, true),
                    (Line, 7, false),
                    (Line, 7, false),
                ],
            ),
            (
                "C",
                Some("G"),
                6,
                vec![(Motorised, 7, false), (Unknown, 7, false)],
            ),
        ]);
        let (m, al) = model(&[("W7", 7, "FRA")], &[("W7", 2)]);
        let ops = vec![op("op", "FRA")];
        let plans = vec![gplan("op", "G", &["A", "B", "C"], &[])];
        let kept = BTreeSet::new();
        let x = Inputs {
            m: &m,
            plans: &plans,
            ops: &ops,
            alloc: Some(&al),
            kept: &kept,
        };
        let (plans_out, rows) = plan(&w, &x);
        let p = &plans_out[0];
        assert_eq!(p.army, "A");
        assert_eq!(
            p.into,
            vec![
                ("B".to_string(), vec!["B/6".to_string()]),
                ("C".to_string(), vec!["C/10".to_string()])
            ],
            "B/7 in battle stays, C/11 unread is not fast"
        );
        let out: usize = p.out.iter().map(|o| o.1.len()).sum();
        assert_eq!(out, 3, "every line division of A out of battle goes out: the mobile army is the fast divisions only: {:?}", p.out);
        assert_eq!(rows[0]["unknown_roles"], json!(1));
        // a source army of the operation keeps a division on each state it stands on
        let c = w.army_index["C"];
        let d = w.armies[c].divs[0];
        w.divs[d].state = Some(8);
        w.armies[c].states = [(7, 1), (8, 1)].into_iter().collect();
        let (plans_out, _) = plan(&w, &x);
        assert!(
            plans_out[0].into.iter().all(|(from, _)| from != "C"),
            "C keeps its front: {:?}",
            plans_out[0].into
        );
        // no axis: nothing
        let al0 = Allocation::default();
        assert!(plan(
            &w,
            &Inputs {
                alloc: Some(&al0),
                ..x
            }
        )
        .0
        .is_empty());
        assert!(plan(&w, &Inputs { alloc: None, ..x }).0.is_empty());
    }

    /// A war bed: the first shed to an army stood applied and every later one went on the same
    /// cause, 35 decided and 1 sent. A shed of other divisions to the same army is a new order.
    #[test]
    fn a_later_shed_to_the_same_army_is_a_new_order_for_the_ledger() {
        use crate::exec_units::control::{Ledger, Sent, SentState};
        let first = shed_cause("A", "B", &["d1".to_string(), "d2".to_string()]);
        let later = shed_cause("A", "B", &["d3".to_string()]);
        let mut l = Ledger::default();
        l.sent.insert(
            "army:A|spill|B".into(),
            Sent {
                hour: 0,
                cause: first.clone(),
                state: SentState::Applied,
                order_id: String::new(),
            },
        );
        assert!(
            !l.may_send("army:A|spill|B", &first, 24, 7 * 24),
            "the same shed is not sent twice"
        );
        assert!(
            l.may_send("army:A|spill|B", &later, 24, 7 * 24),
            "a shed of other divisions goes"
        );
    }

    /// The operation row's `main_axis` (the air lane's close-support weight) is the enemy states
    /// across the main-axis stretch of that operation's war, empty for another war or no axis.
    #[test]
    fn the_operation_row_names_the_enemy_states_of_its_main_axis() {
        let w = super::super::synth::line(4, 60, 3.0);
        let m = super::super::front::FrontModel::build(
            &w,
            &Default::default(),
            &Default::default(),
            &super::super::odds::GroundRules::vanilla(),
        );
        let s = &m.segments[1];
        assert!(!s.enemy_states.is_empty());
        assert_eq!(
            op_main_axis(&m, Some(&s.key), std::slice::from_ref(&s.tag)),
            s.enemy_states
        );
        assert!(op_main_axis(&m, Some(&s.key), &["OTHER".to_string()]).is_empty());
        assert!(op_main_axis(&m, None, std::slice::from_ref(&s.tag)).is_empty());
    }

    /// THE CLOSING ARM IS THE MOBILE ARMY: the operation asks which army closes, its divisions
    /// (fast first) and its stretch; a mobile army on another border is not the arm; no mobile
    /// army on the attacking side: None (the closing step then has no arm of fast divisions).
    #[test]
    fn the_closing_arm_of_an_operation_is_its_mobile_army() {
        use Role::{Armour, Line, Motorised};
        let w = world(&[
            (
                "M",
                None,
                6,
                vec![(Line, 7, false), (Armour, 7, false), (Motorised, 7, false)],
            ),
            (
                "W",
                None,
                6,
                vec![
                    (Armour, 9, false),
                    (Armour, 9, false),
                    (Armour, 9, false),
                    (Armour, 9, false),
                ],
            ),
            ("L", None, 6, vec![(Armour, 7, false)]),
        ]);
        let (mut m, _) = model(&[("P7", 7, "POL"), ("F9", 9, "FRA")], &[]);
        m.div_segment.insert(0, 0);
        m.div_segment.insert(1, 0);
        let mobile: BTreeSet<String> = ["M".to_string(), "W".to_string()].into_iter().collect();
        let arm = closing_arm(&w, &m, &mobile, &["POL".into()])
            .expect("the mobile army on the Polish side");
        assert_eq!(arm.army, "M");
        assert_eq!(arm.fast, 2);
        assert_eq!(
            arm.divisions,
            vec!["M/1".to_string(), "M/2".to_string(), "M/0".to_string()],
            "fast first"
        );
        assert_eq!(arm.stretch.as_deref(), Some("P7"));
        assert!(arm.arrow.is_empty());
        // L stands on the Polish side but is not mobile: never the arm; with no mobile army on
        // the side (W covers France), no arm
        assert!(closing_arm(
            &w,
            &m,
            &["W".to_string()].into_iter().collect(),
            &["POL".into()]
        )
        .is_none());
        assert_eq!(
            closing_arm(&w, &m, &mobile, &["FRA".into()]).map(|a| a.army),
            Some("W".to_string())
        );
    }
}
