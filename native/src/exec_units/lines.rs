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
    plans: &[GroupPlan],
) -> (Vec<Order>, Vec<Value>) {
    // the armies of a group plan fight by the group's lines, not by their own
    let in_group: BTreeSet<String> = plans.iter().flat_map(|p| p.armies.iter().cloned()).collect();
    let group_border: BTreeSet<StateId> = plans.iter().flat_map(|p| p.border.iter().copied()).collect();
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
            if a.divs.is_empty() || reshaped.contains(&army) || drawn.contains(&army) || in_group.contains(&army) {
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
            // with a group plan standing, the war is fought by it: armies outside it hold
            if !plans.is_empty() {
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
            // the stall clock runs only while the plan executes (an offensive that does not
            // execute is re-executed by the control step, never a stall)
            if a.executing {
                ledger.executing_since.entry(army.clone()).or_insert(hour);
            } else {
                ledger.executing_since.remove(&army);
                if offensive {
                    records.push(json!({"kind": "fault", "fault": "offensive_not_executing", "code": "offensive_not_executing", "army": army,
                        "operation": op.id, "hour": hour, "reason": "an offensive stands and the plan does not execute: executed again, not a stall"}));
                }
            }
            if offensive && a.executing {
                if let Some(sent) = ledger.sent.get(&format!("army:{army}|offensive")) {
                    let obj = sent.cause.rsplit(':').next().and_then(|x| x.parse::<StateId>().ok());
                    let ran_from = ledger.executing_since.get(&army).copied().unwrap_or(hour).max(sent.hour);
                    if let Some(o) = obj.filter(|o| !w.is_own(*o)) {
                        if hour - ran_from >= allowed_h && sent.state != SentState::Pending {
                            stalled = Some(o);
                            offensive = false;
                            records.push(json!({"kind": "axis_stalled", "army": army, "operation": op.id, "hour": hour, "objective": o,
                                "days": (hour - ran_from) as f64 / DAY as f64, "allowed_days": allowed_h as f64 / DAY as f64, "attack_p": p_here}));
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
            // dropping a stalled objective never leaves the army without one: the war's
            // objective (the capital), else the stalled one again
            let mut fallback_why = None;
            if cands.is_empty() {
                if let Some(o) = war_objective(w, m, &op.enemies).or(stalled) {
                    fallback_why = Some(if stalled.is_some() { "its only objective was marked stalled: the war's objective instead" } else { "no state across its piece: the war's objective" });
                    cands.push((o, rows.get(&o).copied().unwrap_or(0)));
                }
            }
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
                    // at war with a front and no enemy state known at all: a fault row
                    records.push(json!({"kind": "fault", "fault": "front_without_offensive", "code": "front_without_offensive", "army": army,
                        "operation": op.id, "hour": hour, "share": facing,
                        "reason": if stalled.is_some() { "its only objective is marked stalled and no war objective is known" } else { "no enemy state across its piece of the border and no war objective known" }}));
                    continue;
                };
                if let Some(why) = fallback_why {
                    records.push(json!({"kind": "objective_fallback", "army": army, "operation": op.id, "hour": hour, "objective": obj, "reason": why}));
                }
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
        // a group army holds by its group's front on the operation's border; a share elsewhere
        // (another enemy's border) still gets its own hold
        if in_group.contains(army) && facing.is_subset(&group_border) {
            continue;
        }
        // ... and that hold covers only the other border: one form per state, never the group's
        let rest: BTreeSet<StateId>;
        let facing = if in_group.contains(army) {
            rest = facing.iter().copied().filter(|s| !group_border.contains(s)).collect();
            &rest
        } else {
            facing
        };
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
        for a in w.armies.iter().filter(|a| !a.divs.is_empty() && !share.contains_key(&a.name) && !reshaped.contains(&a.name) && !in_group.contains(&a.name)) {
            if !a.orders.iter().any(|o| o.kind == "front") {
                records.push(json!({"kind": "fault", "fault": "army_without_front", "army": a.name, "hour": hour,
                    "reason": "at war with divisions and no piece of the border"}));
            }
        }
    }
    (orders, records)
}

/// THE SIMPLE WAR PLAN of one active land operation (owner's standing guidance: few front lines,
/// executed battle plans carry the war, one army-group front, extra lines only for spearheads
/// and holds): the army group standing most on the target's border at war fights it with ONE
/// group front along that whole border, ONE group offensive at the objective that ends the war
/// (the target's capital state, then the next by value as each falls), executed and read back
/// executing every game hour; a lapse is re-executed at once. The share and cover rules keep
/// every other border; they never decide whether this war is fought.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupPlan {
    pub op: String,
    pub group: String,
    /// the operation's enemies we are at war with on this border
    pub enemies: Vec<String>,
    pub armies: BTreeSet<String>,
    /// the own states on the target's hostile border
    pub border: BTreeSet<StateId>,
    pub objective: Option<StateId>,
}

/// The objective that ends the war: the target's state of most victory points it still controls
/// (its capital), else the enemy state across the border with the highest value.
fn war_objective(w: &World, m: &FrontModel, enemies: &[String]) -> Option<StateId> {
    let theirs = |s: &&super::world::StateInfo| s.owner.as_deref().is_some_and(|o| enemies.iter().any(|e| e == o)) && !w.is_own(s.id);
    if let Some(s) = w.states.values().filter(theirs).filter(|s| s.vp > 0.0).max_by(|a, b| a.vp.total_cmp(&b.vp).then(b.id.cmp(&a.id))) {
        return Some(s.id);
    }
    m.segments
        .iter()
        .filter(|g| g.relation == Relation::War && enemies.contains(&g.tag))
        .flat_map(|g| g.enemy_states.iter().copied())
        .filter(|s| !w.is_own(*s))
        .max_by(|a, b| objective_value(w, *a, None).total_cmp(&objective_value(w, *b, None)).then(b.cmp(a)))
}

/// The active land operations' group plans: each operation at war with its target takes the army
/// group with the most divisions standing on that border (one operation per group; the
/// operation with the most own divisions on its border chooses first). An operation with no
/// group left waits (its armies hold their borders).
pub fn group_plans(ops: &[Operation], w: &World, m: &FrontModel) -> Vec<GroupPlan> {
    let mut cand: Vec<(u32, &Operation, Vec<String>, BTreeSet<StateId>)> = Vec::new();
    for op in ops.iter().filter(|o| o.owns() && o.kind == Kind::Land) {
        let enemies: Vec<String> = op
            .enemies
            .iter()
            .filter(|e| m.segments.iter().any(|g| g.relation == Relation::War && &g.tag == *e))
            .cloned()
            .collect();
        if enemies.is_empty() {
            continue;
        }
        let border: BTreeSet<StateId> =
            m.segments.iter().filter(|g| g.relation == Relation::War && enemies.contains(&g.tag)).map(|g| g.own_state).collect();
        let on: u32 = w.armies.iter().map(|a| a.states.iter().filter(|(s, _)| border.contains(s)).map(|(_, k)| *k).sum::<u32>()).sum();
        cand.push((on, op, enemies, border));
    }
    cand.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    // a group's divisions on a border; its home is the operation's border it stands on most (a
    // group never leaves its home border for another operation's)
    let on = |g: &super::world::Group, border: &BTreeSet<StateId>| -> u32 {
        g.armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .map(|a| a.states.iter().filter(|(s, _)| border.contains(s)).map(|(_, k)| *k).sum::<u32>())
            .sum()
    };
    let home: BTreeMap<String, String> = w
        .groups
        .iter()
        .filter_map(|g| {
            cand.iter()
                .map(|c| (on(g, &c.3), &c.1.id))
                .filter(|(n, _)| *n > 0)
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(a.1)))
                .map(|(_, id)| (g.name.clone(), id.clone()))
        })
        .collect();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for (_, op, enemies, border) in cand {
        let best = w
            .groups
            .iter()
            .filter(|g| !taken.contains(&g.name) && home.get(&g.name) == Some(&op.id))
            .map(|g| (on(g, &border), g))
            .filter(|(n, _)| *n > 0)
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.name.cmp(&a.1.name)));
        let Some((_, g)) = best else { continue };
        taken.insert(g.name.clone());
        let armies: BTreeSet<String> =
            g.armies.iter().filter(|a| w.army_index.get(*a).is_some_and(|i| !w.armies[*i].divs.is_empty())).cloned().collect();
        if armies.is_empty() {
            continue;
        }
        out.push(GroupPlan { op: op.id.clone(), group: g.name.clone(), objective: war_objective(w, m, &enemies), enemies, armies, border });
    }
    out
}

/// Whether the group's plan executes: its root front reads executing (a live bed: the armies'
/// own flags stay false under an executing group root), or every army of the group does.
pub fn group_executing(w: &World, p: &GroupPlan) -> bool {
    w.groups.iter().filter(|g| g.name == p.group).flat_map(|g| g.orders.iter()).any(|o| o.kind == "front" && o.executing)
        || p.armies.iter().all(|a| w.army_index.get(a).is_some_and(|i| w.armies[*i].executing))
}

/// Whether the group holds a front on the target's border.
pub fn group_front(w: &World, p: &GroupPlan) -> bool {
    w.groups.iter().filter(|g| g.name == p.group).flat_map(|g| g.orders.iter()).any(|o| o.kind == "front")
}

/// The group's live offensive targets (an offensive whose states are not all ours).
pub fn group_offensive(w: &World, p: &GroupPlan) -> Option<Vec<StateId>> {
    let live = |o: &super::world::PlanOrder| o.kind == "offensive" && !o.states.is_empty() && o.states.iter().any(|s| !w.is_own(*s));
    let g: Vec<&super::world::PlanOrder> = w.groups.iter().filter(|g| g.name == p.group).flat_map(|g| g.orders.iter()).collect();
    g.iter()
        .flat_map(|o| std::iter::once(*o).chain(o.children.iter()))
        .find(|o| live(o))
        .map(|o| o.states.clone())
}

/// The simple plan's orders for this hour: the group front, the group offensive at the
/// objective, the execute; a group not executing for a game day is a fault (it is re-executed
/// at once whenever the lapse is seen).
pub fn simple_war(plans: &[GroupPlan], w: &World, ledger: &mut Ledger, hour: GameHour) -> (Vec<Order>, Vec<Value>) {
    let mut orders = Vec::new();
    let mut records = Vec::new();
    for p in plans {
        let g = &p.group;
        let gobj = format!("group:{g}");
        // the group's ROOT front: our group front read back (Verified), or a group front in the
        // read with no army of the group on a front of its own (a live bed: the group offensive
        // failed on a group that had only per-army fronts and no root yet)
        let root_read_back = ledger.sent.get(&format!("{gobj}|front")).is_some_and(|s| s.state == SentState::Applied);
        let own_fronts = p.armies.iter().filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i])).any(|a| a.orders.iter().any(|o| o.kind == "front"));
        // (a group front in the read after our own group front was sent is that root)
        let ours = ledger.sent.get(&format!("{gobj}|front")).is_some_and(|s| !matches!(s.state, SentState::Refused(_)));
        let front = root_read_back || (group_front(w, p) && (ours || !own_fronts));
        let off = group_offensive(w, p);
        let executing = group_executing(w, p);
        // one order under a ledger key `{obj}|{kind}` (obj `group:<g>` or `army:<a>`)
        #[allow(clippy::too_many_arguments)]
        let push = |ledger: &mut Ledger, obj: &str, kind: &str, tool: &str, args: Value, cause: String, value: f64, settle: GameHour, why: String| -> Option<(Order, Value)> {
            let key = format!("{obj}|{kind}");
            let changed = ledger.sent.get(&key).is_some_and(|s| s.cause != cause);
            if !changed && !ledger.may_send_after(&key, &cause, hour, settle) {
                return None;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(key, Sent { hour, cause: cause.clone(), state: SentState::Pending, order_id: id.clone() });
            let rec = json!({"kind": "battle_line", "operation": p.op, "hour": hour, "chosen": tool, "args": args, "group_plan": true, "reason": why});
            let object = match obj.split_once(':') {
                Some(("group", n)) => format!("army_group:{n}"),
                _ => obj.to_string(),
            };
            Some((Order { id, lane: LANE, tool: tool.into(), args, objects: vec![object], cause, value, expect: None, undoes: vec![] }, rec))
        };
        let against: Value = if p.enemies.len() == 1 { json!(p.enemies[0]) } else { json!(p.enemies) };
        if !front {
            if let Some((o, r)) = push(
                ledger,
                &gobj,
                "front",
                "hoi4_army_front",
                json!({"army": g, "against": against, "own_states": p.border.iter().take(64).collect::<Vec<_>>()}),
                format!("{}:group_front", p.op),
                3.0,
                SETTLE,
                format!("{}: one army-group front along the whole border with {} ({} own states)", p.op, p.enemies.join(","), p.border.len()),
            ) {
                orders.push(o);
                records.push(r);
            }
            continue;
        }
        // AN ORDER FORM THE GAME DOES NOT APPLY IS REPLACED, NOT REPEATED (a live war bed: the
        // group offensive Posted then NotApplied three times, 26 fault rows and no change): two
        // failures of a form by its read-back, or one route failure, and the next form that
        // gives the same effect goes in the same hour; the fault row names the failed form
        // THE GROUP ROOT KEEPS ITS DIVISIONS while the group plan stands (a live war bed ended
        // with four root fronts at 0 divisions, the 26 placed at creation taken by per-army
        // fronts drawn later on the same border): a root front that loses divisions, and one
        // at 0, is a fault row in the same hour naming our orders on the group's armies since
        // the last read (none: the game's losses or another hand)
        for o in w.groups.iter().filter(|x| &x.name == g).flat_map(|x| x.orders.iter()).filter(|o| o.kind == "front") {
            let k = format!("{g}|{}", o.id);
            let before = ledger.root_divs.insert(k.clone(), (o.divisions, hour));
            if let Some((n0, h0)) = before {
                if o.divisions < n0 {
                    let by: Vec<String> = ledger.sent.iter()
                        .filter(|(key, s)| s.hour >= h0 && p.armies.iter().any(|a| key.starts_with(&format!("army:{a}|")) || key.contains(&format!("+{a}")))
                            && !key.ends_with("|execute"))
                        .map(|(key, s)| format!("{key} ({})", s.order_id))
                        .collect();
                    let fault = if o.divisions == 0 { "group_root_emptied" } else { "group_root_shrank" };
                    if o.divisions == 0 || !by.is_empty() {
                        records.push(json!({"kind": "fault", "fault": fault, "code": fault, "operation": p.op, "group": g, "front": o.id,
                            "hour": hour, "divisions": o.divisions, "was": n0, "since": h0, "orders": by,
                            "reason": if by.is_empty() { "the group's root front lost divisions with no order of ours on its armies: losses or another hand".to_string() }
                                else { format!("the group's root front fell from {n0} to {} divisions after our orders on its armies", o.divisions) }}));
                    }
                }
            }
        }
        // EXECUTING WITHOUT AN OFFENSIVE IS NO OPERATION (a live bed: armies executed bare
        // fronts for 25 days and took nothing): with no offensive standing for the group, an army
        // executing a bare front for a game day is a fault row, and counts once a day against
        // the offensive's current form (the ladder moves on)
        let bare_off = group_offensive(w, p).is_none();
        let mut bare: Vec<(String, GameHour)> = Vec::new();
        for a in p.armies.iter().filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i])) {
            if bare_off && a.executing && !army_offensive(w, a) {
                let since = *ledger.bare_since.entry(a.name.clone()).or_insert(hour);
                if hour - since >= DAY && (hour - since) % DAY == 0 {
                    bare.push((a.name.clone(), since));
                }
            } else {
                ledger.bare_since.remove(&a.name);
            }
        }
        if !bare.is_empty() {
            // once per group and game day, whatever the number of armies
            let f = ledger.form_fails.entry(format!("{gobj}|offensive")).or_insert((0, String::new()));
            f.0 += 1;
            f.1 = "executing_without_offensive".into();
            records.push(json!({"kind": "fault", "fault": "executing_without_offensive", "code": "executing_without_offensive",
                "operation": p.op, "group": g, "armies": bare, "hour": hour,
                "reason": "armies execute fronts with no offensive for a game day: no ground is taken; counted once against the offensive's form"}));
        }
        let (off_fails, off_code) = ledger.form_failures(&format!("{gobj}|offensive"));
        let (ex_fails, ex_code) = ledger.form_failures(&format!("{gobj}|execute"));
        let armies: Vec<&super::world::Army> = p.armies.iter().filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i])).collect();
        // the group offensive stands when the read shows it OR its own read-back attached it (a
        // live bed: Verified with group_attached while the group's read lists no offensive; the
        // re-send answered inproc_channel): what the read-back shows attached is never re-sent
        let attached = p.objective.is_some_and(|obj| {
            ledger.sent.get(&format!("{gobj}|offensive")).is_some_and(|s| s.state == SentState::Applied && s.cause == format!("{}:offensive:{obj}", p.op))
        });
        let off = off.or_else(|| attached.then(|| p.objective.into_iter().collect()));
        let per_army_off = off.is_none() && off_fails >= 2;
        // ONE FORM PER ARMY: under the group form an army's own front is removed (an army on its
        // own front does not follow the group's offensive); under the per-army form it stays
        if !per_army_off && root_read_back {
            for a in &armies {
                // a front on the group's border is a second form: removed (a front only on another
                // enemy's border is that army's hold there and stays; the hold is redrawn without
                // the group's states)
                for o in a.orders.iter().filter(|o| o.kind == "front" && (o.states.is_empty() || o.states.iter().any(|s| p.border.contains(s)))) {
                    if let Some((ord, r)) = push(ledger, &format!("army:{}", a.name), &format!("delete:{}", o.id), "hoi4_army_plan",
                        json!({"army": a.name, "delete_order": o.id}), format!("{}:one_form:group", p.op), 2.0, SETTLE,
                        format!("{}: {} follows the group front; its own front {} is removed (one form per army)", p.op, a.name, o.id)) {
                        orders.push(ord);
                        records.push(r);
                    }
                }
            }
        }
        if off.is_none() {
            let Some(obj) = p.objective else {
                records.push(json!({"kind": "fault", "fault": "group_without_objective", "code": "group_without_objective", "operation": p.op,
                    "group": g, "hour": hour, "reason": "at war with a group front and no enemy state to attack"}));
                continue;
            };
            if !per_army_off {
                if let Some((o, r)) = push(
                    ledger,
                    &gobj,
                    "offensive",
                    "hoi4_army_offensive",
                    json!({"army": g, "state_id": obj}),
                    format!("{}:offensive:{obj}", p.op),
                    3.0,
                    SETTLE,
                    format!("{}: one army-group offensive at state {obj}, the objective that ends the war", p.op),
                ) {
                    orders.push(o);
                    records.push(r);
                }
            } else {
                // the next form: one offensive per army at the same objective, from the army's
                // part of the group front; an army with no front of its own first draws one
                let mut sent = Vec::new();
                for a in &armies {
                    if army_offensive(w, a) {
                        continue;
                    }
                    let aobj = format!("army:{}", a.name);
                    let got = if a.orders.iter().any(|o| o.kind == "front") {
                        push(ledger, &aobj, "offensive", "hoi4_army_offensive", json!({"army": a.name, "state_id": obj}),
                            format!("{}:offensive:{obj}:per_army", p.op), 3.0, SETTLE,
                            format!("{}: the group offensive was not applied ({off_fails} failures, {off_code}): {} attacks state {obj} from its part of the group front", p.op, a.name))
                    } else {
                        let own: Vec<StateId> = a.states.keys().copied().filter(|s| p.border.contains(s)).collect();
                        let own: Vec<StateId> = if own.is_empty() { p.border.iter().copied().take(64).collect() } else { own };
                        push(ledger, &aobj, "front", "hoi4_army_front", json!({"army": a.name, "against": against, "own_states": own}),
                            format!("{}:front:per_army", p.op), 3.0, SETTLE,
                            format!("{}: the group offensive was not applied and {} has no front of its own under the group front: its own front first, then its offensive at {obj}", p.op, a.name))
                    };
                    if let Some((o, r)) = got {
                        sent.push(json!([a.name, o.tool]));
                        orders.push(o);
                        records.push(r);
                    }
                }
                if !sent.is_empty() {
                    records.push(json!({"kind": "fault", "fault": "order_form_replaced", "code": off_code, "operation": p.op, "group": g, "hour": hour,
                        "form_failed": "group offensive", "failures": off_fails, "replacement": "per-army offensives at the objective", "orders": sent,
                        "reason": format!("the group offensive at state {obj} came back not applied ({off_code}); replaced in the same hour by one offensive per army")}));
                }
            }
        }
        if executing {
            ledger.idle_since.remove(g);
            continue;
        }
        let since = *ledger.idle_since.entry(g.clone()).or_insert(hour);
        let idle_day = hour - since >= DAY;
        if off.is_some() && hour - since >= EXECUTE_SETTLE {
            records.push(json!({"kind": "fault", "fault": "offensive_not_executing", "code": "offensive_not_executing", "operation": p.op, "group": g,
                "hour": hour, "since": since, "attached_by_read_back": attached,
                "reason": "an offensive stands on the group's front and the front does not execute: execute sent again by the next form"}));
        }
        // EXECUTE NEVER WAITS FOR AN OFFENSIVE THAT DOES NOT COME: an army executes as soon as
        // an offensive of its own or of its group reads back
        let ready: Vec<&&super::world::Army> = armies.iter().filter(|a| !a.executing && (off.is_some() || army_offensive(w, a))).collect();
        let per_army_ex = ex_fails >= 2 || per_army_off || idle_day;
        let mut sent = Vec::new();
        if !per_army_ex {
            if off.is_some() {
                if let Some((o, r)) = push(ledger, &gobj, "execute", "hoi4_army_plan", json!({"army": g, "execute": true}),
                    format!("{}:execute:since{since}", p.op), 4.0, EXECUTE_SETTLE,
                    format!("{}: the group's plan executes (not executing since hour {since})", p.op)) {
                    orders.push(o);
                    records.push(r);
                }
            }
        } else {
            for a in &ready {
                if let Some((o, r)) = push(ledger, &format!("army:{}", a.name), "execute", "hoi4_army_plan", json!({"army": a.name, "execute": true}),
                    format!("{}:execute:since{since}:per_army", p.op), 4.0, EXECUTE_SETTLE,
                    format!("{}: {} executes as soon as its offensive reads back (the group execute is replaced)", p.op, a.name)) {
                    sent.push(json!(a.name));
                    orders.push(o);
                    records.push(r);
                }
            }
        }
        if idle_day || !sent.is_empty() {
            let not_exec: Vec<&str> = armies.iter().filter(|a| !a.executing).map(|a| a.name.as_str()).collect();
            let form_failed = if ex_fails >= 2 { format!("group execute ({ex_fails} failures, {ex_code})") }
                else if per_army_off { "group offensive (no group plan to execute)".to_string() }
                else if idle_day { "group execute (not executing for a game day)".to_string() }
                else { String::new() };
            records.push(json!({"kind": "fault", "fault": if idle_day { "group_not_executing" } else { "order_form_replaced" },
                "code": if idle_day { "group_not_executing".to_string() } else { ex_code.clone() }, "operation": p.op, "group": g,
                "hour": hour, "since": since, "not_executing": not_exec, "form_failed": form_failed,
                "replacement": if per_army_ex { "execute per army" } else { "group execute" }, "orders": sent,
                "reason": "at war in an active operation, armies of the group not executing: the next form of execute went in the same hour"}));
        }
    }
    (orders, records)
}

/// Whether the army holds a live offensive of its own (its plan or a line under it).
fn army_offensive(w: &World, a: &super::world::Army) -> bool {
    let live = |o: &super::world::PlanOrder| o.kind == "offensive" && !o.states.is_empty() && o.states.iter().any(|s| !w.is_own(*s));
    a.orders.iter().flat_map(|o| std::iter::once(o).chain(o.children.iter())).any(live)
}

/// An execute not read back within this many game hours is judged from the armies read again.
pub const EXECUTE_SETTLE: GameHour = 6;
