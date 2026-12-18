//! THE ONE MOBILE ARMY OF A GROUP ON THE MAIN AXIS (owner, 16 Dec, "Attack width": attacks are
//! army-level, armour massed on the best stretch; the group front only holds). Five recorded wars
//! had no axis at war and the group's tank and motorised divisions spread over its whole front
//! under one group arrow. For each group that stands on the main axis's stretch, the army of the
//! group holding most fast divisions (by the division's role, `World::role`) becomes its mobile
//! army; the group's other ready fast divisions (out of battle) go into it up to its limit, and
//! the line divisions it holds go out to the group's other armies with room, so it stays under
//! its limit. A division in battle is never moved. A role not read (Unknown) is never counted as
//! fast. A source army keeps a division on each state it stands on (its front stays held).
//! Returns the plan and its row; the structure pass turns it into Detach orders.

use serde_json::{json, Value};

use super::world::{StateId, World};

/// One group's mobile army and the divisions to move.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MobilePlan {
    pub group: String,
    pub army: String,
    /// (from army, divisions) fast divisions into the mobile army
    pub into: Vec<(String, Vec<String>)>,
    /// (into army, divisions) line divisions out of the mobile army to make room
    pub out: Vec<(String, Vec<String>)>,
}

/// The plan for every group whose armies stand on the axis's own state; with its decision rows.
pub fn plan(w: &World, axis_state: Option<StateId>) -> (Vec<MobilePlan>, Vec<Value>) {
    let mut plans = Vec::new();
    let mut rows = Vec::new();
    let Some(axis) = axis_state else {
        return (plans, rows);
    };
    for g in &w.groups {
        let armies: Vec<&super::world::Army> =
            g.armies.iter().filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i])).filter(|a| !a.divs.is_empty()).collect();
        if !armies.iter().any(|a| a.states.contains_key(&axis)) {
            continue;
        }
        let fast_of = |a: &super::world::Army| a.divs.iter().filter(|i| w.role(**i).fast()).count();
        let unknown: usize = armies.iter().flat_map(|a| a.divs.iter()).filter(|i| matches!(w.role(**i), super::world::Role::Unknown)).count();
        let Some(mob) = armies.iter().filter(|a| fast_of(a) > 0).max_by(|a, b| fast_of(a).cmp(&fast_of(b)).then(b.name.cmp(&a.name))) else {
            rows.push(json!({"kind": "mobile_army", "group": g.name, "axis_state": axis, "chosen": null, "unknown_roles": unknown,
                "reason": "no division of the group reads fast: no mobile army (a role not read counts as not fast)"}));
            continue;
        };
        let limit = mob.limit as usize;
        let mut size = mob.divs.len();
        let mut p = MobilePlan { group: g.name.clone(), army: mob.name.clone(), ..Default::default() };
        // the line divisions of the mobile army that may leave (out of battle), to the others' room
        let mut line_out: Vec<usize> = mob.divs.iter().copied().filter(|i| !w.role(*i).fast() && !w.divs[*i].in_combat).collect();
        let mut room: Vec<(String, usize)> =
            armies.iter().filter(|a| a.name != mob.name).map(|a| (a.name.clone(), (a.limit as usize).saturating_sub(a.divs.len()))).collect();
        for a in armies.iter().filter(|a| a.name != mob.name) {
            // the source army keeps its front: a division stays on each state it stands on
            let spare = a.divs.len().saturating_sub(a.states.len().max(1));
            let ready: Vec<usize> = a.divs.iter().copied().filter(|i| w.role(*i).fast() && !w.divs[*i].in_combat).take(spare).collect();
            let mut moved = Vec::new();
            for i in ready {
                if size >= limit {
                    // room by a line division out into an army with room
                    let Some(l) = line_out.pop() else { break };
                    let Some(r) = room.iter_mut().find(|r| r.1 > 0) else {
                        line_out.push(l);
                        break;
                    };
                    r.1 -= 1;
                    match p.out.iter_mut().find(|o| o.0 == r.0) {
                        Some(o) => o.1.push(w.divs[l].id.clone()),
                        None => p.out.push((r.0.clone(), vec![w.divs[l].id.clone()])),
                    }
                    size -= 1;
                }
                moved.push(w.divs[i].id.clone());
                size += 1;
            }
            if !moved.is_empty() {
                p.into.push((a.name.clone(), moved));
            }
        }
        rows.push(json!({"kind": "mobile_army", "group": g.name, "axis_state": axis, "chosen": mob.name, "fast_in_it": fast_of(mob),
            "limit": limit, "into": p.into, "out": p.out, "unknown_roles": unknown,
            "reason": "the group's army with most fast divisions is its mobile army on the main axis: the group's ready fast divisions go into it, its line divisions out to the others' room"}));
        plans.push(p);
    }
    (plans, rows)
}

/// The operation's main axis for the `units:operation` row (`main_axis`, read by the air lane for
/// its close support): the enemy states across the allocation's main-axis stretch, when that
/// stretch faces one of the operation's enemies; empty otherwise (no axis, or another war's).
pub fn op_main_axis(m: &super::front::FrontModel, axis: Option<&String>, enemies: &[String]) -> Vec<StateId> {
    axis.and_then(|k| m.by_key.get(k))
        .map(|i| &m.segments[*i])
        .filter(|s| enemies.contains(&s.tag))
        .map(|s| s.enemy_states.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::world::{Army, Div, Group, Role};

    /// The western bed: an army group of three armies on the main axis, its fast divisions
    /// spread over all three. The army with most of them is the mobile army; the others' ready
    /// fast divisions go into it, its line divisions go out to keep it under its limit; a fast
    /// division in battle stays; an unread role is not fast.
    #[test]
    fn a_groups_ready_fast_divisions_gather_in_one_army_on_the_main_axis() {
        let mut w = World { player: Some("GER".into()), ..Default::default() };
        // A: 3 fast + 3 line (limit 6); B: 1 fast + 1 fast in battle + 2 line; C: 1 fast + 1 unknown
        let spec: [(&str, Role, bool); 12] = [
            ("A", Role::Armour, false), ("A", Role::Armour, false), ("A", Role::Motorised, false),
            ("A", Role::Line, false), ("A", Role::Line, false), ("A", Role::Line, false),
            ("B", Role::Armour, false), ("B", Role::Armour, true), ("B", Role::Line, false), ("B", Role::Line, false),
            ("C", Role::Motorised, false), ("C", Role::Unknown, false),
        ];
        for (i, (a, r, fight)) in spec.iter().enumerate() {
            w.divs.push(Div { id: format!("d{i}"), army: Some(a.to_string()), in_combat: *fight, read: true, role: *r, ..Default::default() });
        }
        for (n, a) in ["A", "B", "C"].iter().enumerate() {
            let divs: Vec<usize> = spec.iter().enumerate().filter(|(_, s)| s.0 == *a).map(|(i, _)| i).collect();
            w.armies.push(Army { name: a.to_string(), group: Some("G".into()), limit: 6, divs, states: [(7, 4)].into_iter().collect(), ..Default::default() });
            w.army_index.insert(a.to_string(), n);
        }
        w.groups.push(Group { name: "G".into(), armies: vec!["A".into(), "B".into(), "C".into()], ..Default::default() });
        let (plans, rows) = plan(&w, Some(7));
        assert_eq!(plans.len(), 1);
        let p = &plans[0];
        assert_eq!(p.army, "A");
        assert_eq!(p.into, vec![("B".to_string(), vec!["d6".to_string()]), ("C".to_string(), vec!["d10".to_string()])], "d7 in battle stays, d11 unread is not fast");
        let out: usize = p.out.iter().map(|o| o.1.len()).sum();
        assert_eq!(out, 2, "two line divisions out so A stays at its limit: {:?}", p.out);
        assert_eq!(rows[0]["unknown_roles"], json!(1));
        // a source army keeps a division on each state it stands on: C on two states gives none
        let c = w.army_index["C"];
        w.armies[c].states.insert(8, 1);
        let (plans, _) = plan(&w, Some(7));
        assert!(plans[0].into.iter().all(|(from, _)| from != "C"), "C keeps its front: {:?}", plans[0].into);
        w.armies[c].states.remove(&8);
        // no axis: nothing
        assert!(plan(&w, None).0.is_empty());
        // a group not on the axis's state: nothing
        assert!(plan(&w, Some(8)).0.is_empty());
    }

    /// The operation row's `main_axis` (the air lane's close-support weight) is the enemy states
    /// across the main-axis stretch of that operation's war, empty for another war or no axis.
    #[test]
    fn the_operation_row_names_the_enemy_states_of_its_main_axis() {
        let w = super::super::synth::line(4, 60, 3.0);
        let m = super::super::front::FrontModel::build(&w, &Default::default(), &Default::default(), &super::super::odds::GroundRules::vanilla());
        let s = &m.segments[1];
        assert!(!s.enemy_states.is_empty());
        assert_eq!(op_main_axis(&m, Some(&s.key), std::slice::from_ref(&s.tag)), s.enemy_states);
        assert!(op_main_axis(&m, Some(&s.key), &["OTHER".to_string()]).is_empty());
        assert!(op_main_axis(&m, None, std::slice::from_ref(&s.tag)).is_empty());
    }
}
