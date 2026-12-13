//! The operations' battle-plan lines: each axis army of a land operation gets a front on its
//! enemy's border (`hoi4_army_front` with `against` and the own states that touch it, the
//! in-process front along that contact), and once the front stands, an offensive line into its
//! first objective not yet taken (`hoi4_army_offensive`). Executing the plan is the control
//! step's (it starts or stops an army that has plan orders as the operation's phase says).
//!
//! An army that already has a front there and an offensive under it gets nothing. Each line goes
//! once per cause through the ledger; the cause carries the game day, so a refused or never-run
//! line is tried again the next day and never twice in one.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::control::{self, Ledger, Sent, SentState, LANE};
use super::core_draft::{GameHour, Order, DAY};
use super::front::{FrontModel, Relation};
use super::ops::{Kind, Operation};
use super::world::{StateId, World};

/// A day: an applied line stands; another is drawn only when the world no longer shows it.
const SETTLE: GameHour = DAY;

/// A state's place on the map (its centre), when read.
fn at(w: &World, s: StateId) -> Option<(f64, f64)> {
    w.state_centre.get(&s).copied()
}

/// The border's own states shared out among the operation's armies: the border is laid out along
/// its longer side, the armies by where they stand, and each army gets a contiguous piece sized by
/// its divisions (at least one state), so together they cover the whole border. Without the
/// states' centres each army keeps the border states it stands in.
pub fn shares(op: &Operation, w: &World, m: &FrontModel) -> BTreeMap<String, BTreeSet<StateId>> {
    let border: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|s| s.relation == Relation::War && op.enemies.contains(&s.tag))
        .map(|s| s.own_state)
        .collect();
    let armies: Vec<&super::world::Army> = op
        .armies()
        .iter()
        .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
        .filter(|a| !a.divs.is_empty())
        .collect();
    let mut out: BTreeMap<String, BTreeSet<StateId>> = BTreeMap::new();
    let placed: Vec<(StateId, (f64, f64))> = border.iter().filter_map(|s| Some((*s, at(w, *s)?))).collect();
    let army_at = |a: &super::world::Army| -> Option<(f64, f64)> {
        let (mut x, mut z, mut n) = (0.0, 0.0, 0.0);
        for (s, k) in &a.states {
            if let Some((sx, sz)) = at(w, *s) {
                x += sx * f64::from(*k);
                z += sz * f64::from(*k);
                n += f64::from(*k);
            }
        }
        (n > 0.0).then(|| (x / n, z / n))
    };
    if placed.len() == border.len() && !placed.is_empty() && armies.iter().all(|a| army_at(a).is_some()) {
        let spread = |f: fn(&(f64, f64)) -> f64| {
            let v: Vec<f64> = placed.iter().map(|p| f(&p.1)).collect();
            v.iter().copied().fold(f64::MIN, f64::max) - v.iter().copied().fold(f64::MAX, f64::min)
        };
        let along: fn(&(f64, f64)) -> f64 = if spread(|p| p.0) >= spread(|p| p.1) { |p| p.0 } else { |p| p.1 };
        let mut line = placed.clone();
        line.sort_by(|a, b| along(&a.1).total_cmp(&along(&b.1)));
        let mut order: Vec<&super::world::Army> = armies.clone();
        order.sort_by(|a, b| along(&army_at(a).unwrap()).total_cmp(&along(&army_at(b).unwrap())));
        let total: usize = order.iter().map(|a| a.divs.len()).sum::<usize>().max(1);
        let n = line.len();
        let mut from = 0usize;
        let mut acc = 0usize;
        for (k, a) in order.iter().enumerate() {
            acc += a.divs.len();
            let mut to = if k + 1 == order.len() { n } else { ((acc * n) as f64 / total as f64).round() as usize };
            to = to.clamp((from + 1).min(n), n);
            let piece: BTreeSet<StateId> = if from < n { line[from..to].iter().map(|p| p.0).collect() } else {
                // more armies than border states: the nearest state
                let me = army_at(a).unwrap();
                line.iter()
                    .min_by(|p, q| {
                        let d = |c: &(f64, f64)| (c.0 - me.0).powi(2) + (c.1 - me.1).powi(2);
                        d(&p.1).total_cmp(&d(&q.1))
                    })
                    .map(|p| p.0)
                    .into_iter()
                    .collect()
            };
            out.insert(a.name.clone(), piece);
            from = to;
        }
        return out;
    }
    for a in armies {
        out.insert(a.name.clone(), a.states.keys().copied().filter(|s| border.contains(s)).collect());
    }
    out
}

/// The value of an enemy state as an objective: its victory points, plus the pull of the enemy's
/// capital (its highest-valued state): the nearer the capital, the more.
fn objective_value(w: &World, s: StateId, capital: Option<StateId>) -> f64 {
    let vp = w.states.get(&s).map_or(0.0, |x| x.vp);
    let pull = match (capital, at(w, s), capital.and_then(|c| at(w, c))) {
        (Some(c), _, _) if c == s => 50.0,
        (Some(_), Some(p), Some(q)) => 20.0 / (1.0 + ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt() / 100.0),
        _ => 0.0,
    };
    vp + pull
}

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
        let share = shares(op, w, m);
        let capital = w
            .states
            .values()
            .filter(|s| s.owner.as_deref().is_some_and(|o| op.enemies.iter().any(|e| e == o)))
            .max_by(|a, b| a.vp.total_cmp(&b.vp))
            .filter(|s| s.vp > 0.0)
            .map(|s| s.id);
        // each axis its own objective: a state another army already aims at is taken last
        let mut claimed: BTreeSet<StateId> = BTreeSet::new();
        for army in op.armies() {
            let Some(&ai) = w.army_index.get(&army) else { continue };
            let a = &w.armies[ai];
            let Some(facing) = share.get(&army).filter(|f| !f.is_empty()).cloned() else { continue };
            if a.divs.is_empty() || reshaped.contains(&army) {
                continue;
            }
            let enemies: Vec<&String> = op
                .enemies
                .iter()
                .filter(|e| m.segments.iter().any(|s| &s.tag == *e && facing.contains(&s.own_state)))
                .collect();
            if enemies.is_empty() {
                continue;
            }
            let front_here = a
                .orders
                .iter()
                .filter(|o| o.kind == "front")
                .find(|o| o.states.is_empty() || o.states.iter().any(|s| facing.contains(s) || m.segments.iter().any(|g| g.own_state == *s && op.enemies.contains(&g.tag))));
            // an offensive still has work while a state it aims at is not ours
            let live = |o: &super::world::PlanOrder| o.states.is_empty() || o.states.iter().any(|s| !w.is_own(*s));
            let offensive = a.orders.iter().any(|o| o.kind == "offensive" && live(o))
                || front_here.is_some_and(|f| f.children.iter().any(|c| live(c)));
            // the enemy states across this army's piece of the border, best first
            // (the states that truly touch the piece when the read says so; else every enemy
            // state of the piece's border segments)
            let segs: BTreeSet<StateId> = m
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War && op.enemies.contains(&s.tag) && facing.contains(&s.own_state))
                .flat_map(|s| s.enemy_states.iter().copied())
                .filter(|s| !w.is_own(*s))
                .collect();
            let touching: BTreeSet<StateId> =
                segs.iter().copied().filter(|e| w.touch.get(e).is_some_and(|t| t.iter().any(|o| facing.contains(o)))).collect();
            let mut across: Vec<StateId> = if touching.is_empty() { segs } else { touching }.into_iter().collect();
            across.sort_by(|x, y| {
                (claimed.contains(x), -objective_value(w, *x, capital)).partial_cmp(&(claimed.contains(y), -objective_value(w, *y, capital))).unwrap()
            });
            let (tool, args, kind, why) = if front_here.is_none() {
                let against: Value = if enemies.len() == 1 { json!(enemies[0]) } else { json!(enemies) };
                (
                    "hoi4_army_front",
                    json!({"army": army, "against": against, "own_states": facing.iter().take(64).collect::<Vec<_>>()}),
                    "front".to_string(),
                    format!("{}: a front on its share of the border with {} ({} own states)", op.id, enemies.iter().map(|e| e.as_str()).collect::<Vec<_>>().join(","), facing.len()),
                )
            } else if !offensive {
                let Some(&obj) = across.first() else {
                    // at war with a front and nothing to attack: a fault row (no named hold here)
                    records.push(json!({"kind": "fault", "fault": "front_without_offensive", "army": army, "operation": op.id,
                        "hour": hour, "share": facing, "reason": "no enemy state touches the army's piece of the border"}));
                    continue;
                };
                // a deep line across the states in front of the army's piece that no other army's
                // line takes (side by side along the border), its objective the most valuable;
                // one state: a line through it
                let mut line: Vec<StateId> = across.iter().copied().filter(|s| *s == obj || !claimed.contains(s)).take(12).collect();
                claimed.extend(line.iter().copied());
                let mut args = json!({"army": army, "state_id": obj});
                if line.len() >= 2 {
                    let along = |s: &StateId| at(w, *s).map_or(f64::from(*s), |p| p.0 + p.1);
                    line.sort_by(|x, y| along(x).total_cmp(&along(y)));
                    args["states"] = json!(line);
                }
                (
                    "hoi4_army_offensive",
                    args,
                    "offensive".to_string(),
                    format!("{}: the offensive into state {obj} (value {:.1}{}) across {} states", op.id,
                        objective_value(w, obj, capital), if capital == Some(obj) { ", the capital" } else { "" }, line.len()),
                )
            } else {
                if let Some(o) = across.first() {
                    claimed.insert(*o);
                }
                continue;
            };
            let key = format!("army:{army}|{kind}");
            let cause = format!("{}:{kind}:{}:day{day}", op.id, args["state_id"]);
            let last = ledger.sent.get(&key).map(|s| format!("{:?}", s.state));
            if !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
                continue;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(key, Sent { hour, cause: cause.clone(), state: SentState::Pending, order_id: id.clone() });
            records.push(json!({"kind": "battle_line", "operation": op.id, "hour": hour, "chosen": tool, "args": args,
                "reason": why, "last": last, "share": facing, "across": across}));
            orders.push(Order {
                id,
                lane: LANE,
                tool: tool.into(),
                args,
                objects: vec![format!("army:{army}")],
                cause,
                // below the plan's execute (4.0): a line never holds back the attack
                value: 3.0,
                expect: None,
                undoes: vec![],
            });
        }
    }
    (orders, records)
}
