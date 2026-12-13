//! The operations' battle-plan lines: each axis army of a land operation gets a front on its
//! enemy's border (`hoi4_army_front` with `against` and the own states that touch it, the
//! in-process front along that contact), and once the front stands, an offensive line into its
//! first objective not yet taken (`hoi4_army_offensive`). Executing the plan is the control
//! step's (it starts or stops an army that has plan orders as the operation's phase says).
//!
//! An army that already has a front there and an offensive under it gets nothing. Each line goes
//! once per cause through the ledger; the cause carries the game day, so a refused or never-run
//! line is tried again the next day and never twice in one.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::control::{self, Ledger, Sent, SentState, LANE};
use super::core_draft::{GameHour, Order, DAY};
use super::front::{FrontModel, Relation};
use super::ops::{Kind, Operation};
use super::world::{StateId, World};

/// A day: an applied line stands; another is drawn only when the world no longer shows it.
const SETTLE: GameHour = DAY;

pub fn draw(
    ops: &[Operation],
    w: &World,
    m: &FrontModel,
    ledger: &mut Ledger,
    hour: GameHour,
    reshaped: &BTreeSet<String>,
) -> (Vec<Order>, Vec<Value>) {
    let mut orders = Vec::new();
    let mut records = Vec::new();
    let day = hour.div_euclid(DAY);
    for op in ops.iter().filter(|o| o.owns() && o.kind == Kind::Land) {
        for axis in &op.axes {
            for army in &axis.armies {
                let Some(&ai) = w.army_index.get(army) else { continue };
                let a = &w.armies[ai];
                if a.divs.is_empty() || reshaped.contains(army) {
                    continue;
                }
                // the own states of this army that touch the enemy (the segments it stands on);
                // the axis's own states when none is read
                let mut facing: BTreeSet<StateId> = m
                    .segments
                    .iter()
                    .filter(|s| s.relation == Relation::War && op.enemies.contains(&s.tag) && a.states.contains_key(&s.own_state))
                    .map(|s| s.own_state)
                    .collect();
                if facing.is_empty() {
                    facing = axis.from_states.iter().copied().collect();
                }
                let enemies: Vec<&String> = op
                    .enemies
                    .iter()
                    .filter(|e| m.segments.iter().any(|s| &s.tag == *e && facing.contains(&s.own_state)))
                    .collect();
                if facing.is_empty() || enemies.is_empty() {
                    continue;
                }
                let front_here = a
                    .orders
                    .iter()
                    .filter(|o| o.kind == "front")
                    .find(|o| o.states.is_empty() || o.states.iter().any(|s| facing.contains(s) || m.segments.iter().any(|g| g.own_state == *s && op.enemies.contains(&g.tag))));
                let offensive = a.orders.iter().any(|o| o.kind == "offensive")
                    || front_here.is_some_and(|f| !f.children.is_empty());
                let (tool, args, kind, why) = if front_here.is_none() {
                    let against: Value = if enemies.len() == 1 { json!(enemies[0]) } else { json!(enemies) };
                    (
                        "hoi4_army_front",
                        json!({"army": army, "against": against, "own_states": facing.iter().take(64).collect::<Vec<_>>()}),
                        "front".to_string(),
                        format!("{}: a front on the border with {} from {} own states", op.id, enemies.iter().map(|e| e.as_str()).collect::<Vec<_>>().join(","), facing.len()),
                    )
                } else if !offensive {
                    let Some(obj) = axis.objectives.iter().copied().find(|s| !w.is_own(*s)) else { continue };
                    (
                        "hoi4_army_offensive",
                        json!({"army": army, "state_id": obj}),
                        format!("offensive|{obj}"),
                        format!("{}: the offensive line into state {obj}", op.id),
                    )
                } else {
                    continue;
                };
                let key = format!("army:{army}|{kind}");
                let cause = format!("{}:{kind}:day{day}", op.id);
                if !ledger.may_send(&key, &cause, hour, SETTLE) {
                    continue;
                }
                let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                ledger.sent.insert(key, Sent { hour, cause: cause.clone(), state: SentState::Pending, order_id: id.clone() });
                records.push(json!({"kind": "battle_line", "operation": op.id, "hour": hour, "chosen": tool, "args": args, "reason": why}));
                orders.push(Order {
                    id,
                    lane: LANE,
                    tool: tool.into(),
                    args,
                    objects: vec![format!("army:{army}")],
                    cause,
                    value: 4.5,
                    expect: None,
                    undoes: vec![],
                });
            }
        }
    }
    (orders, records)
}
