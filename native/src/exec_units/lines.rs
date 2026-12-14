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

/// Where an army stands: the centre of its states weighted by its divisions, when read.
fn army_at(w: &World, a: &super::world::Army) -> Option<(f64, f64)> {
    let (mut x, mut z, mut n) = (0.0, 0.0, 0.0);
    for (s, k) in &a.states {
        if let Some((sx, sz)) = at(w, *s) {
            x += sx * f64::from(*k);
            z += sz * f64::from(*k);
            n += f64::from(*k);
        }
    }
    (n > 0.0).then(|| (x / n, z / n))
}

/// Every own state on a hostile border at war (any enemy at war, not only an operation's target).
pub fn hostile_border(m: &FrontModel) -> BTreeSet<StateId> {
    m.segments.iter().filter(|s| s.relation == Relation::War).map(|s| s.own_state).collect()
}

/// THE SHARES: every hostile border state at war in exactly one army's share (asserted by the
/// caller; a state with no army is returned as uncovered). An army keeps the border states it
/// stands in (the one with the most divisions there takes a state two armies stand in; no army
/// leaves its piece before its relief stands on it); a state nobody stands in goes to the
/// nearest army (by the states' centres; else the army standing in a province next to it; else
/// the army with the fewest states); an army on no border state then relieves the largest share
/// of the state nearest to it. An exclave (East Prussia) is held by the army standing there.
/// `out` are armies that cannot hold anything this hour (merged away).
pub fn border_shares(w: &World, m: &FrontModel, out: &BTreeSet<String>) -> (BTreeMap<String, BTreeSet<StateId>>, Vec<StateId>) {
    let border = hostile_border(m);
    let armies: Vec<&super::world::Army> = w.armies.iter().filter(|a| !a.divs.is_empty() && !out.contains(&a.name)).collect();
    let mut share: BTreeMap<String, BTreeSet<StateId>> = BTreeMap::new();
    if armies.is_empty() {
        return (share, border.into_iter().collect());
    }
    // province neighbours of each own state (for the fallback without centres)
    let mut touches: BTreeMap<StateId, BTreeSet<StateId>> = BTreeMap::new();
    for p in w.provs.values() {
        for (n, _) in &p.neighbours {
            if let Some(q) = w.provs.get(n) {
                if q.state != p.state {
                    touches.entry(p.state).or_default().insert(q.state);
                }
            }
        }
    }
    for &st in &border {
        let standing = armies.iter().filter(|a| a.states.get(&st).copied().unwrap_or(0) > 0).max_by(|x, y| {
            (x.states[&st], std::cmp::Reverse(&x.name)).cmp(&(y.states[&st], std::cmp::Reverse(&y.name)))
        });
        let pick = standing.copied().or_else(|| {
            let c = at(w, st)?;
            armies
                .iter()
                .filter_map(|a| Some((*a, army_at(w, a)?)))
                .min_by(|x, y| {
                    let d = |p: &(f64, f64)| (p.0 - c.0).powi(2) + (p.1 - c.1).powi(2);
                    d(&x.1).total_cmp(&d(&y.1))
                })
                .map(|x| x.0)
        });
        let pick = pick
            .or_else(|| armies.iter().copied().find(|a| a.states.keys().any(|s| touches.get(&st).is_some_and(|t| t.contains(s)))))
            .or_else(|| armies.iter().copied().min_by_key(|a| (share.get(&a.name).map_or(0, BTreeSet::len), a.name.clone())));
        if let Some(a) = pick {
            share.entry(a.name.clone()).or_default().insert(st);
        }
    }
    // relief: an army on no border state takes the state nearest to it from the largest share
    for a in &armies {
        if share.get(&a.name).is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let Some(big) = share.iter().filter(|(_, s)| s.len() >= 2).max_by_key(|(n, s)| (s.len(), std::cmp::Reverse((*n).clone()))).map(|(n, _)| n.clone()) else { continue };
        let me = army_at(w, a);
        let give = share[&big]
            .iter()
            .copied()
            .min_by(|x, y| {
                let d = |s: &StateId| match (me, at(w, *s)) {
                    (Some(p), Some(q)) => (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2),
                    _ => f64::from(*s),
                };
                d(x).total_cmp(&d(y))
            })
            .unwrap();
        share.get_mut(&big).unwrap().remove(&give);
        share.entry(a.name.clone()).or_default().insert(give);
    }
    let covered: BTreeSet<StateId> = share.values().flatten().copied().collect();
    let uncovered = border.iter().copied().filter(|s| !covered.contains(s)).collect();
    (share, uncovered)
}

/// The operation's armies' shares (the global shares, restricted to the operation's armies).
pub fn shares(op: &Operation, w: &World, m: &FrontModel) -> BTreeMap<String, BTreeSet<StateId>> {
    let (all, _) = border_shares(w, m, &BTreeSet::new());
    let mine = op.armies();
    all.into_iter().filter(|(a, _)| mine.contains(a)).collect()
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

/// How many rows of enemy states an army's offensive may reach on its piece: one, and one more
/// for each step the attack can carry: the odds on its segments (the attacker's share p of the
/// odds model) above even, and supply on its side not short (own_supply under the enemy's is a
/// row less). The tool draws ONE line into one target state, or across several states side by
/// side (`states`); depth is the target's row, the game's own pathing advances the front to it.
pub fn depth_rows(segs: &[&super::front::Segment]) -> usize {
    if segs.is_empty() {
        return 1;
    }
    let n = segs.len() as f64;
    let p = segs.iter().map(|g| g.attack.p).sum::<f64>() / n;
    let short = segs.iter().any(|g| matches!((g.own_supply, g.enemy_supply), (Some(o), Some(e)) if o < e));
    // p in [0.5, 1): one more row per sixth above even (odds of 2:1 reach the third row)
    let extra = if p > 0.5 { ((p - 0.5) * 6.0).floor() as usize } else { 0 };
    (1 + extra).saturating_sub(usize::from(short)).max(1)
}

/// Enemy states by row from the first row, through the province graph's neighbours (row 0 is
/// the first row); without the graph the first row only.
fn rows_from(w: &World, first: &BTreeSet<StateId>, reach: usize, enemy: impl Fn(StateId) -> bool) -> BTreeMap<StateId, usize> {
    let mut adj: BTreeMap<StateId, BTreeSet<StateId>> = BTreeMap::new();
    for p in w.provs.values() {
        for (n, _) in &p.neighbours {
            if let Some(q) = w.provs.get(n) {
                if q.state != p.state && q.state != 0 && p.state != 0 {
                    adj.entry(p.state).or_default().insert(q.state);
                }
            }
        }
    }
    let mut out: BTreeMap<StateId, usize> = first.iter().map(|s| (*s, 0)).collect();
    let mut ring: Vec<StateId> = first.iter().copied().collect();
    for r in 1..reach {
        let mut next = Vec::new();
        for s in &ring {
            for t in adj.get(s).into_iter().flatten() {
                if !out.contains_key(t) && enemy(*t) {
                    out.insert(*t, r);
                    next.push(*t);
                }
            }
        }
        ring = next;
    }
    out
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
    // every hostile border state at war in exactly one army's share
    let (share, uncovered) = border_shares(w, m, &BTreeSet::new());
    {
        let mut seen: BTreeSet<StateId> = BTreeSet::new();
        for st in share.values().flatten() {
            assert!(seen.insert(*st), "border state {st} in two shares");
        }
    }
    // each army's share once a game day (and on the lane's first hour): the battery's row
    if hour.rem_euclid(DAY) == 0 || ledger.sent.is_empty() {
        records.push(json!({"kind": "shares", "hour": hour, "shares": share, "uncovered": uncovered}));
    }
    for st in &uncovered {
        records.push(json!({"kind": "fault", "fault": "hostile_border_uncovered", "state": st, "hour": hour,
            "reason": "a hostile border state at war with no army to hold it"}));
    }
    let at_war: BTreeSet<&String> = m.segments.iter().filter(|g| g.relation == Relation::War).map(|g| &g.tag).collect();
    let mut drawn: BTreeSet<String> = BTreeSet::new();
    for op in ops.iter().filter(|o| o.owns() && o.kind == Kind::Land) {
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
            if a.divs.is_empty() || reshaped.contains(&army) || drawn.contains(&army) {
                continue;
            }
            // the front holds its whole share against every enemy at war there; the offensive
            // goes only against the operation's enemies
            let enemies: Vec<&String> = at_war
                .iter()
                .copied()
                .filter(|e| m.segments.iter().any(|s| s.relation == Relation::War && &s.tag == *e && facing.contains(&s.own_state)))
                .collect();
            if enemies.is_empty() || !enemies.iter().any(|e| op.enemies.contains(e)) {
                continue;
            }
            drawn.insert(army.clone());
            let front_here = a
                .orders
                .iter()
                .filter(|o| o.kind == "front")
                .find(|o| o.states.is_empty() || o.states.iter().any(|s| facing.contains(s) || m.segments.iter().any(|g| g.own_state == *s && op.enemies.contains(&g.tag))));
            // an offensive still has work while a state it aims at is not ours
            let live = |o: &super::world::PlanOrder| o.states.is_empty() || o.states.iter().any(|s| !w.is_own(*s));
            let mut offensive = a.orders.iter().any(|o| o.kind == "offensive" && live(o))
                || front_here.is_some_and(|f| f.children.iter().any(live));
            // a stalled axis: its objective not taken in the days the odds give it (one day per
            // even chance: 1/p days at the attacker's share p on the army's segments, at least
            // two); its objective is handed on (the neighbour may take it) and it draws the next
            let p_here = {
                let g: Vec<f64> = m.segments.iter().filter(|g| g.relation == Relation::War && facing.contains(&g.own_state)).map(|g| g.attack.p).collect();
                if g.is_empty() { 0.5 } else { g.iter().sum::<f64>() / g.len() as f64 }
            };
            let allowed_h = ((1.0 / p_here.max(0.05)).ceil().max(2.0) * DAY as f64) as GameHour;
            let mut stalled: Option<StateId> = None;
            if offensive {
                if let Some(sent) = ledger.sent.get(&format!("army:{army}|offensive")) {
                    let obj = sent.cause.rsplit(':').next().and_then(|x| x.parse::<StateId>().ok());
                    if let Some(o) = obj.filter(|o| !w.is_own(*o)) {
                        if hour - sent.hour >= allowed_h && sent.state != SentState::Pending {
                            stalled = Some(o);
                            offensive = false;
                            records.push(json!({"kind": "axis_stalled", "army": army, "operation": op.id, "hour": hour, "objective": o,
                                "days": (hour - sent.hour) as f64 / DAY as f64, "allowed_days": allowed_h as f64 / DAY as f64, "attack_p": p_here}));
                        }
                    }
                }
            }
            // the enemy states across this army's piece of the border (the states that truly
            // touch the piece when the read says so; else every enemy state of the piece's border
            // segments): the first row
            let segs: BTreeSet<StateId> = m
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War && op.enemies.contains(&s.tag) && facing.contains(&s.own_state))
                .flat_map(|s| s.enemy_states.iter().copied())
                .filter(|s| !w.is_own(*s))
                .collect();
            let touching: BTreeSet<StateId> =
                segs.iter().copied().filter(|e| w.touch.get(e).is_some_and(|t| t.iter().any(|o| facing.contains(o)))).collect();
            let mut first: BTreeSet<StateId> = if touching.is_empty() { segs } else { touching };
            // our own states the enemy holds next to the piece: retakes
            for (st, t) in &w.touch {
                let ours = w.player.is_some() && w.states.get(st).and_then(|x| x.owner.as_deref()) == w.player.as_deref();
                if ours && !w.is_own(*st) && t.iter().any(|o| facing.contains(o)) {
                    first.insert(*st);
                }
            }
            // deeper rows through the enemy's own map (province graph), as far as the army can
            // carry the attack: its odds and supply on its piece decide the reach
            let segs_here: Vec<&super::front::Segment> =
                m.segments.iter().filter(|g| g.relation == Relation::War && facing.contains(&g.own_state)).collect();
            let reach = depth_rows(&segs_here);
            let rows = rows_from(w, &first, reach, |s| !w.is_own(s) && w.states.get(&s).is_none_or(|x| x.owner.as_deref().is_none_or(|o| op.enemies.iter().any(|e| e == o))));
            let prior: BTreeSet<StateId> = op.axes.iter().filter(|x| x.armies.contains(&army)).flat_map(|x| x.objectives.iter().copied()).collect();
            let pocket: BTreeSet<StateId> = op.pocket.as_ref().map(|p| p.neck.iter().copied().collect()).unwrap_or_default();
            let pocket_vp: f64 = op.pocket.as_ref().map_or(0.0, |p| p.states.iter().filter_map(|s| w.states.get(s)).map(|x| x.vp).sum());
            // value toward the war's end: victory points and the capital's pull, the neck that
            // closes the operation's pocket (the pocket's points), the route's objectives as a
            // prior; a state farther away counts less (one row nearer is worth the reach)
            let me = w.player.as_deref();
            let score = |st: StateId, row: usize| -> f64 {
                // our own state the enemy holds: a retake, first priority
                if me.is_some() && w.states.get(&st).and_then(|x| x.owner.as_deref()) == me {
                    return 1e6 - row as f64;
                }
                let mut v = objective_value(w, st, capital);
                if pocket.contains(&st) {
                    v += pocket_vp.max(1.0);
                }
                if prior.contains(&st) {
                    v += 1.0;
                }
                v / (1.0 + row as f64)
            };
            let mut cands: Vec<(StateId, usize)> = rows.iter().map(|(s, r)| (*s, *r)).filter(|(s, _)| Some(*s) != stalled).collect();
            cands.sort_by(|x, y| {
                (claimed.contains(&x.0), -score(x.0, x.1), x.1, x.0).partial_cmp(&(claimed.contains(&y.0), -score(y.0, y.1), y.1, y.0)).unwrap()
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
                let Some(&(obj, row)) = cands.first() else {
                    // at war with a front and nothing to attack: a fault row (no named hold here)
                    records.push(json!({"kind": "fault", "fault": "front_without_offensive", "army": army, "operation": op.id,
                        "hour": hour, "share": facing, "reason": "no enemy state touches the army's piece of the border"}));
                    continue;
                };
                // the line runs across the objective's row: the unclaimed states of that row
                // (side by side, the way the game's AI draws its offensive), the objective in it
                let mut line: Vec<StateId> = cands
                    .iter()
                    .filter(|(s, r)| *r == row && (*s == obj || !claimed.contains(s)))
                    .map(|x| x.0)
                    .take(12)
                    .collect();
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
                    format!("{}: the offensive into state {obj} (value {:.1}{}{}, row {} of a reach of {reach}) across {} states", op.id,
                        objective_value(w, obj, capital), if capital == Some(obj) { ", the capital" } else { "" },
                        if pocket.contains(&obj) { ", the pocket's neck" } else { "" }, row + 1, line.len()),
                )
            } else {
                // its live line's targets are its own: no other army aims there
                for o in a.orders.iter().filter(|o| o.kind == "offensive").chain(front_here.iter().flat_map(|f| f.children.iter())) {
                    claimed.extend(o.states.iter().copied());
                }
                continue;
            };
            let key = format!("army:{army}|{kind}");
            // an offensive's cause is its objective: a taken objective's next one goes out in
            // the same hour (a different cause), never the same one twice within its settle
            let cause = if kind == "offensive" { format!("{}:offensive:{}", op.id, args["state_id"]) } else { format!("{}:{kind}:day{day}", op.id) };
            let last = ledger.sent.get(&key).map(|s| format!("{:?}", s.state));
            let next_objective = kind == "offensive" && ledger.sent.get(&key).is_some_and(|s| s.cause != cause);
            if !next_objective && !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
                continue;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(key, Sent { hour, cause: cause.clone(), state: SentState::Pending, order_id: id.clone() });
            records.push(json!({"kind": "battle_line", "operation": op.id, "hour": hour, "chosen": tool, "args": args,
                "reason": why, "last": last, "share": facing, "candidates": cands, "reach": reach}));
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
    // the rest of the hostile border: armies in no operation against the enemy they face hold
    // their share with a front (a named hold: no offensive owed)
    for (army, facing) in &share {
        if drawn.contains(army) || reshaped.contains(army) || facing.is_empty() {
            continue;
        }
        let Some(&ai) = w.army_index.get(army) else { continue };
        let a = &w.armies[ai];
        let enemies: Vec<&String> = at_war
            .iter()
            .copied()
            .filter(|e| m.segments.iter().any(|s| s.relation == Relation::War && &s.tag == *e && facing.contains(&s.own_state)))
            .collect();
        if a.divs.is_empty() || enemies.is_empty() {
            continue;
        }
        if a.orders.iter().any(|o| o.kind == "front" && (o.states.is_empty() || o.states.iter().any(|s| facing.contains(s)))) {
            continue;
        }
        let key = format!("army:{army}|front");
        let cause = format!("hold:front:day{day}");
        if !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
            records.push(json!({"kind": "fault", "fault": "army_without_front", "army": army, "hour": hour, "share": facing,
                "reason": "at war with divisions and a share of the border, no front yet (its order waits for the read)"}));
            continue;
        }
        let against: Value = if enemies.len() == 1 { json!(enemies[0]) } else { json!(enemies) };
        let args = json!({"army": army, "against": against, "own_states": facing.iter().take(64).collect::<Vec<_>>()});
        let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
        ledger.sent.insert(key, Sent { hour, cause: cause.clone(), state: SentState::Pending, order_id: id.clone() });
        records.push(json!({"kind": "battle_line", "hour": hour, "chosen": "hoi4_army_front", "args": args, "hold": true,
            "reason": format!("a hold: {army} holds its share of the border ({} states) against {}", facing.len(),
                enemies.iter().map(|e| e.as_str()).collect::<Vec<_>>().join(","))}));
        orders.push(Order { id, lane: LANE, tool: "hoi4_army_front".into(), args, objects: vec![format!("army:{army}")], cause, value: 3.0, expect: None, undoes: vec![] });
    }
    // an army with divisions and no share at war (a reserve no plan names): a fault row
    if !at_war.is_empty() {
        for a in w.armies.iter().filter(|a| !a.divs.is_empty() && !share.contains_key(&a.name) && !reshaped.contains(&a.name)) {
            if !a.orders.iter().any(|o| o.kind == "front") {
                records.push(json!({"kind": "fault", "fault": "army_without_front", "army": a.name, "hour": hour,
                    "reason": "at war with divisions and no piece of the border"}));
            }
        }
    }
    (orders, records)
}
