//! AN ENEMY THAT CAPITULATES RELEASES EVERYTHING TIED TO IT (a live campaign: the first enemy
//! capitulated and its army group kept its front on the border that no longer existed for the
//! rest of the game, the group-plan guard refused every order moving its armies, the operation
//! against it restarted three times against nothing, and the next front had no divisions for
//! ten months).
//!
//! On the capitulation (an edge, once per enemy) the lane
//! - ends every operation whose enemies have all capitulated (released to the allocator) and
//!   never lets the plan row re-create it while they stay capitulated;
//! - deletes the group and army plan orders drawn against that enemy: a group whose recorded
//!   enemies (from the lane's own group plans) have all capitulated, or a group no live
//!   operation draws whose orders touch no hostile state any more;
//! - lets the emit guard pass the released groups' armies at once (their plan is being deleted,
//!   it does not stand), and forgets the group's sent front so the group can be planned again;
//! - writes one `enemy_capitulated` row naming what was released.
//!
//! The world read already keeps capitulated enemies out of `enemies` and `hostile`
//! ([`super::world::World::capitulated`]), so holds, fallbacks and `at_war_with` move with it.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::control::{self, Ledger, Sent, SentState, LANE};
use super::core_draft::{GameHour, Order, DAY};
use super::ops::{Operation, Phase};
use super::world::{PlanOrder, World};

/// What the lane remembers about capitulations between hours.
#[derive(Clone, Debug, Default)]
pub struct CapState {
    /// enemies whose capitulation has been answered (the row written)
    pub seen: BTreeSet<String>,
    /// operation id -> its enemies, ended because all of them capitulated
    pub ended: BTreeMap<String, Vec<String>>,
    /// operations ended this hour, for the row
    ended_now: Vec<(String, Vec<String>)>,
    /// army group -> the enemies of the lane's last group plan drawn for it
    pub group_enemies: BTreeMap<String, BTreeSet<String>>,
    /// army group -> the plan order ids deleted on a capitulation: the guard passes its armies
    /// while the read still shows one of them
    pub released: BTreeMap<String, BTreeSet<i64>>,
    /// (group, plan order id) already named in a `group_plan_released` row: a delete sent again
    /// (it never reached the game, or the read still shows it) is not a second release
    pub reported: BTreeSet<(String, i64)>,
    /// army group with a front no live operation draws -> the hour it was first seen so
    /// ([`release`]: handed to a next owner within a day, else released)
    pub orphan_since: BTreeMap<String, GameHour>,
}

fn all_capitulated(enemies: &[String], w: &World) -> bool {
    !enemies.is_empty() && enemies.iter().all(|e| w.capitulated.contains(e))
}

/// Ends the operations whose every enemy has capitulated (once), and drops a plan row's
/// re-creation of one of them. Called after the plan's operations are read, before they step.
pub fn end_operations(st: &mut CapState, ops: &mut Vec<Operation>, w: &World, hour: GameHour) {
    st.ended.retain(|_, en| all_capitulated(en, w));
    // the plan row re-created this hour (the ended operation was dropped from memory after its
    // record days): due or not, it is not made again while its enemies stay capitulated (a live
    // campaign: re-created not due, woken and ended again every 30 days, eight times)
    ops.retain(|o| {
        !(st.ended.contains_key(&o.id) && o.phase == Phase::Prepare && o.started == hour)
    });
    for o in ops.iter_mut() {
        // a due operation, owning or waiting for its execute condition, ends with its enemies
        if o.due && o.live() && all_capitulated(&o.enemies, w) {
            let by = format!("the capitulation of {}", o.enemies.join(","));
            o.displace(hour, &by);
            st.ended.insert(o.id.clone(), o.enemies.clone());
            st.ended_now.push((o.id.clone(), o.enemies.clone()));
        }
    }
}

/// The lane's group plans this hour: which enemies each group is drawn against.
pub fn note_groups<'a>(st: &mut CapState, plans: impl Iterator<Item = (&'a str, &'a [String])>) {
    for (g, enemies) in plans {
        if !enemies.is_empty() {
            st.group_enemies
                .insert(g.to_string(), enemies.iter().cloned().collect());
        }
    }
}

/// Does a plan order still face a hostile state (its states, or a state beside them)?
fn faces_hostile(o: &PlanOrder, w: &World) -> bool {
    let hostile = |s: &u32| w.controller(*s).is_some_and(|c| w.hostile.contains(c));
    o.states.iter().any(|s| {
        hostile(s)
            || w.adj.get(s).into_iter().flatten().any(hostile)
            || w.touch.get(s).into_iter().flatten().any(hostile)
    })
}

/// Is every state of the order known to the read (a state the read does not cover says nothing)?
fn known(o: &PlanOrder, w: &World) -> bool {
    !o.states.is_empty() && o.states.iter().all(|s| w.controller(*s).is_some())
}

/// The capitulation step: deletes the plans drawn against capitulated enemies, releases their
/// groups to the guard, and writes one `enemy_capitulated` row per newly capitulated enemy.
/// `live_groups` are the groups a live operation draws this hour.
pub fn release(
    st: &mut CapState,
    w: &World,
    live_groups: &BTreeSet<String>,
    ledger: &mut Ledger,
    hour: GameHour,
) -> (Vec<Order>, Vec<Value>) {
    let mut orders = Vec::new();
    let mut rows = Vec::new();
    // a released group whose read no longer shows a deleted order stands on its own again
    st.released.retain(|g, ids| {
        w.groups
            .iter()
            .any(|x| &x.name == g && x.orders.iter().any(|o| ids.contains(&o.id)))
    });
    let new: Vec<String> = w.capitulated.difference(&st.seen).cloned().collect();
    let edge = !new.is_empty();
    // A GROUP FRONT ALWAYS HAS A LIVING OWNER (a live campaign: the western operation went free,
    // its army group of 47 divisions kept its front and offensive for 172 days, the control step
    // skips every army of a group with a front, and nobody executed or released them): a group
    // front no live operation draws is handed to the next owner within a day or released
    st.orphan_since.retain(|g, _| {
        !live_groups.contains(g)
            && w.groups
                .iter()
                .any(|x| &x.name == g && x.orders.iter().any(|o| o.kind == "front"))
    });
    for grp in w
        .groups
        .iter()
        .filter(|g| !live_groups.contains(&g.name) && g.orders.iter().any(|o| o.kind == "front"))
    {
        if !st.orphan_since.contains_key(&grp.name) {
            st.orphan_since.insert(grp.name.clone(), hour);
            let divisions: usize = grp
                .armies
                .iter()
                .filter_map(|a| w.army_index.get(a))
                .map(|i| w.armies[*i].divs.len())
                .sum();
            let at_war = grp
                .orders
                .iter()
                .any(|o| o.kind == "front" && faces_hostile(o, w));
            rows.push(json!({"kind": "fault", "fault": "group_front_without_owner", "hour": hour, "group": grp.name, "armies": grp.armies,
                "divisions": divisions, "drawn_for": st.group_enemies.get(&grp.name), "faces_war": at_war,
                "then": if at_war { "kept: it holds a border at war until an operation on that enemy adopts it" } else { "released after a day" },
                "reason": "the group has a front no live operation draws: a next owner takes it within a day, else its plan is released to the allocator"}));
        }
    }
    for grp in &w.groups {
        if grp.orders.is_empty() {
            continue;
        }
        let drawn_for = st.group_enemies.get(&grp.name).cloned();
        // A FRONT AT WAR IS NEVER RELEASED TO NOTHING (a live campaign: two group fronts of 59
        // and 48 divisions facing the enemy at war were deleted for want of an owner, and the
        // divisions in plans fell from 107 to 12): an operation on that enemy adopts it
        // ([`super::ops::adopt_groups`]); with none, the front stays and holds the border
        let at_war = grp
            .orders
            .iter()
            .any(|o| o.kind == "front" && faces_hostile(o, w));
        let orphaned = st
            .orphan_since
            .get(&grp.name)
            .is_some_and(|h| hour - h >= DAY)
            && !at_war;
        let stale = orphaned
            || match drawn_for {
                Some(ref en) if !live_groups.contains(&grp.name) => {
                    en.iter().all(|e| w.capitulated.contains(e))
                }
                None if edge && !live_groups.contains(&grp.name) => grp
                    .orders
                    .iter()
                    .all(|o| known(o, w) && !faces_hostile(o, w)),
                _ => false,
            };
        if !stale {
            continue;
        }
        let mut deleted = Vec::new();
        for o in &grp.orders {
            let key = format!("group:{}|capitulated:{}", grp.name, o.id);
            let cause = format!(
                "{}:{}:{}",
                if orphaned { "orphaned" } else { "capitulated" },
                drawn_for
                    .as_ref()
                    .map(|e| e.iter().cloned().collect::<Vec<_>>().join(","))
                    .unwrap_or_default(),
                o.id
            );
            if !ledger.may_send_after(&key, &cause, hour, DAY) {
                continue;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key,
                Sent {
                    hour,
                    cause: cause.clone(),
                    state: SentState::Pending,
                    order_id: id.clone(),
                },
            );
            orders.push(Order {
                id,
                lane: LANE,
                tool: "hoi4_army_plan".into(),
                args: json!({"army": grp.name, "delete_order": o.id}),
                objects: vec![format!("army_group:{}", grp.name)],
                cause,
                value: 4.0,
                expect: None,
                undoes: vec![],
            });
            if st.reported.insert((grp.name.clone(), o.id)) {
                deleted.push(json!({"id": o.id, "kind": o.kind, "states": o.states, "divisions": o.divisions}));
            }
        }
        // the group's sent front no longer stands: it may be planned again on a live border
        let prefix = format!("group:{}|", grp.name);
        ledger.sent.retain(|k, _| {
            !(k.starts_with(&prefix) && (k.ends_with("|front") || k.contains("|offensive")))
        });
        st.released
            .entry(grp.name.clone())
            .or_default()
            .extend(grp.orders.iter().map(|o| o.id));
        // (its recorded enemies stay: a delete the game refused is sent again a day later)
        if !deleted.is_empty() {
            let divisions: usize = grp
                .armies
                .iter()
                .filter_map(|a| w.army_index.get(a))
                .map(|i| w.armies[*i].divs.len())
                .sum();
            rows.push(json!({"kind": "group_plan_released", "hour": hour, "group": grp.name, "armies": grp.armies, "divisions": divisions,
                "deleted": deleted, "drawn_for": drawn_for,
                "reason": if orphaned { "the group's front had no living owner for a day: its orders are deleted and its armies go to the allocator" }
                    else { "the group's plan faces only capitulated enemies: its orders are deleted and its armies go to the allocator" }}));
        }
    }
    for tag in new {
        let ops: Vec<&String> = st
            .ended_now
            .iter()
            .filter(|(_, en)| en.contains(&tag))
            .map(|(id, _)| id)
            .collect();
        let groups: Vec<&Value> = rows
            .iter()
            .filter(|r| r["kind"] == "group_plan_released")
            .map(|r| &r["group"])
            .collect();
        let divisions: u64 = rows
            .iter()
            .filter(|r| r["kind"] == "group_plan_released")
            .filter_map(|r| r["divisions"].as_u64())
            .sum();
        rows.push(json!({"kind": "enemy_capitulated", "hour": hour, "enemy": tag, "operations_ended": ops, "groups_released": groups,
            "divisions_released": divisions, "orders_deleted": orders.len(), "enemies_left": w.enemies,
            "reason": "an enemy capitulated: its operations end, the plans against it are deleted and its armies return to the allocator for the fronts in need"}));
        st.seen.insert(tag);
    }
    st.ended_now.clear();
    (orders, rows)
}

/// The groups the guard must not treat as planned this hour: released ones.
pub fn released_groups(st: &CapState) -> BTreeSet<String> {
    st.released.keys().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::world::Group;

    /// Campaign 8 (audit fault 2): AG4, 47 divisions, kept op_france's group front from 05.09 to
    /// 10.30 after the operation went free; nobody executed or released it. A group front no
    /// live operation draws gets a fault row at once and is released after a day unless an
    /// operation takes it again.
    #[test]
    fn a_group_front_without_a_living_owner_is_released_within_a_day() {
        let front = PlanOrder {
            id: 7,
            kind: "front".into(),
            states: vec![28],
            ..Default::default()
        };
        let offensive = PlanOrder {
            id: 8,
            kind: "offensive".into(),
            states: vec![28],
            ..Default::default()
        };
        let w = World {
            groups: vec![Group {
                name: "AG4".into(),
                armies: vec!["Army 5".into()],
                orders: vec![front, offensive],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut st = CapState::default();
        let mut ledger = Ledger::default();
        let live: BTreeSet<String> = ["AG4".to_string()].into_iter().collect();
        // owned: nothing
        let (o, r) = release(&mut st, &w, &live, &mut ledger, 100);
        assert!(o.is_empty() && r.is_empty());
        // its owner ends: a fault row names it, nothing deleted yet (a next owner may take it)
        let none = BTreeSet::new();
        let (o, r) = release(&mut st, &w, &none, &mut ledger, 200);
        assert!(o.is_empty());
        assert!(
            r.iter()
                .any(|x| x["fault"] == "group_front_without_owner" && x["group"] == "AG4"),
            "{r:?}"
        );
        // taken again within the day: the clock restarts
        let _ = release(&mut st, &w, &live, &mut ledger, 210);
        let (o, r) = release(&mut st, &w, &none, &mut ledger, 220);
        assert!(o.is_empty() && r.iter().any(|x| x["fault"] == "group_front_without_owner"));
        // a day without an owner: both orders deleted, the group released to the allocator
        let (o, r) = release(&mut st, &w, &none, &mut ledger, 220 + DAY);
        assert_eq!(
            o.iter().filter(|x| x.args["delete_order"].is_i64()).count(),
            2,
            "{o:?}"
        );
        assert!(
            r.iter().any(|x| x["kind"] == "group_plan_released"
                && x["reason"].as_str().unwrap().contains("no living owner")),
            "{r:?}"
        );
        assert!(released_groups(&st).contains("AG4"));
    }

    /// The recorded West (decision_record 70589, 73402): group fronts of 59 and 48 divisions
    /// facing France at war were deleted for want of an owner while op_france was alive; the
    /// divisions in plans fell from 107 to 12. A front at war is adopted by the operation on that
    /// enemy, and with none it is kept, never released to nothing.
    #[test]
    fn a_group_front_at_war_is_adopted_or_kept_never_released() {
        use crate::exec_units::world::StateInfo;
        let front = PlanOrder {
            id: 119,
            kind: "front".into(),
            states: vec![42],
            divisions: 59,
            ..Default::default()
        };
        let mut w = World {
            groups: vec![Group {
                name: "Army Group 3".into(),
                armies: vec!["Army 7".into(), "Army 5".into()],
                orders: vec![front],
                ..Default::default()
            }],
            ..Default::default()
        };
        w.states.insert(
            42,
            StateInfo {
                controller: Some("FRA".into()),
                ..Default::default()
            },
        );
        w.hostile.insert("FRA".into());
        let mut st = CapState::default();
        let mut ledger = Ledger::default();
        let none = BTreeSet::new();
        let (_, r) = release(&mut st, &w, &none, &mut ledger, 100);
        assert!(
            r.iter()
                .any(|x| x["fault"] == "group_front_without_owner" && x["faces_war"] == true),
            "{r:?}"
        );
        let (o, r) = release(&mut st, &w, &none, &mut ledger, 100 + 2 * DAY);
        assert!(
            o.is_empty() && !r.iter().any(|x| x["kind"] == "group_plan_released"),
            "a front at war stays: {o:?} {r:?}"
        );
        // the live operation on that enemy takes the group as an axis
        let mut ops = vec![Operation::new("op_france", vec!["FRA".into()], vec![], 100)];
        let rows = crate::exec_units::ops::adopt_groups(&mut ops, &w, 100 + 2 * DAY);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(ops[0].armies().contains("Army 7") && ops[0].armies().contains("Army 5"));
        assert!(
            crate::exec_units::ops::adopt_groups(&mut ops, &w, 100 + 3 * DAY).is_empty(),
            "adopted once"
        );
        // a split group: one army taken by another live operation; the free one is adopted, never
        // left without an owner
        let other = Operation::new(
            "op_side",
            vec!["BEL".into()],
            vec![crate::exec_units::ops::Axis {
                group: None,
                armies: vec!["Army 7".into()],
                from_states: vec![],
                objectives: vec![],
            }],
            100,
        );
        let mut ops = vec![
            other,
            Operation::new("op_france", vec!["FRA".into()], vec![], 100),
        ];
        let rows = crate::exec_units::ops::adopt_groups(&mut ops, &w, 100 + 2 * DAY);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["armies"], serde_json::json!(["Army 5"]), "{rows:?}");
        assert!(ops[1].armies().contains("Army 5") && !ops[1].armies().contains("Army 7"));
        // a front facing no enemy at war is still released after its day
        w.hostile.clear();
        let mut st = CapState::default();
        let _ = release(&mut st, &w, &none, &mut ledger, 1000);
        let (o, _) = release(&mut st, &w, &none, &mut ledger, 1000 + DAY);
        assert_eq!(o.len(), 1, "{o:?}");
    }
}
