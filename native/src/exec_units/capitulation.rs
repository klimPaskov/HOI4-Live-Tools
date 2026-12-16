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
}

fn all_capitulated(enemies: &[String], w: &World) -> bool {
    !enemies.is_empty() && enemies.iter().all(|e| w.capitulated.contains(e))
}

/// Ends the operations whose every enemy has capitulated (once), and drops a plan row's
/// re-creation of one of them. Called after the plan's operations are read, before they step.
pub fn end_operations(st: &mut CapState, ops: &mut Vec<Operation>, w: &World, hour: GameHour) {
    st.ended.retain(|_, en| all_capitulated(en, w));
    ops.retain(|o| {
        !(st.ended.contains_key(&o.id)
            && o.owns()
            && o.phase == Phase::Prepare
            && o.started == hour)
    });
    for o in ops.iter_mut() {
        if o.owns() && all_capitulated(&o.enemies, w) {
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
    for grp in &w.groups {
        if grp.orders.is_empty() {
            continue;
        }
        let drawn_for = st.group_enemies.get(&grp.name).cloned();
        let stale = match drawn_for {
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
                "capitulated:{}:{}",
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
            deleted.push(
                json!({"id": o.id, "kind": o.kind, "states": o.states, "divisions": o.divisions}),
            );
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
                "reason": "the group's plan faces only capitulated enemies: its orders are deleted and its armies go to the allocator"}));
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
