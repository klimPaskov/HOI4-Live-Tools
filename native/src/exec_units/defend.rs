//! THE DEFENCE ANSWERS (every hour): an own state next to hostile-held ground with no division of
//! ours in it (the wars read's `threatened_state_undefended`), and an own state the enemy now
//! holds, each get divisions the same hour: the nearest by hops of the least needed ones (no task
//! or a reserve first, then the screens of peaceful borders; the holds of a war front only while
//! no land operation runs), never a division an operation claims, one in a battle or one without
//! the organisation to march. An undefended state is manned (the divisions go and hold); a lost
//! state is retaken by an attack from next to it, valued against the offensive it would draw
//! from: while an operation runs, only the divisions it does not need go, and a retake with none
//! is a row (deferred), not a raid on the operation.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{json, Value};

use super::alloc::{Allocation, Hops, Task};
use super::control::{Intent, OpIntents};
use super::core_draft::{GameHour, DAY};
use super::front::{FrontModel, Relation};
use super::world::{StateId, World};

#[derive(Clone, Debug, PartialEq)]
pub struct DefendParams {
    /// divisions sent at most to one undefended state
    pub guard_max: usize,
    /// divisions sent at most to retake one lost state
    pub retake_max: usize,
    /// organisation share a division needs to be sent
    pub min_org: f64,
    /// states of one fallback line manned at most (a fallback line the group plan keeps its army from)
    pub fallback_max: usize,
    /// divisions whose defence order came back without effect (refused, judged undelivered) or
    /// that control could not order, in the last game day: the answer goes around them (the
    /// lane fills it from the ledger, control::Ledger::failed_since)
    pub failed: BTreeSet<String>,
    /// divisions a cut-off stretch keeps (they stand on it or belong to its holder): each may
    /// answer only a state of its own stretch, the states given (the lane fills it from its
    /// stretches; the lane's stretch guard drops any other order of theirs, so naming one for
    /// another state is a hold on paper that never gets an order)
    pub stretch: BTreeMap<String, BTreeSet<StateId>>,
}

impl Default for DefendParams {
    fn default() -> Self {
        DefendParams {
            guard_max: 2,
            retake_max: 4,
            min_org: 0.5,
            fallback_max: 3,
            failed: BTreeSet::new(),
            stretch: BTreeMap::new(),
        }
    }
}

impl DefendParams {
    /// `units.defend` keys over the defaults.
    pub fn from_plan(plan: &Value) -> DefendParams {
        let d = DefendParams::default();
        let v = &plan["units"]["defend"];
        DefendParams {
            guard_max: v["guard_max"].as_u64().map_or(d.guard_max, |x| x as usize),
            retake_max: v["retake_max"]
                .as_u64()
                .map_or(d.retake_max, |x| x as usize),
            min_org: v["min_org"].as_f64().unwrap_or(d.min_org),
            fallback_max: v["fallback_max"]
                .as_u64()
                .map_or(d.fallback_max, |x| x as usize),
            failed: BTreeSet::new(),
            stretch: BTreeMap::new(),
        }
    }
}

/// What the defence answers this hour.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub intents: OpIntents,
    pub records: Vec<Value>,
    /// states where divisions of no army stand near a state this answer could not man in full:
    /// the layout folds them into an army this hour, before the day's creation limit
    pub fold_now: std::collections::BTreeSet<StateId>,
}

/// The defence's events: (kind, state) for each undefended threatened own state and each lost
/// own state.
pub fn events(w: &World) -> Vec<(&'static str, StateId)> {
    let me = w.player.as_deref();
    let hostile_held = |s: &StateId| {
        w.states
            .get(s)
            .and_then(|x| x.controller.as_deref())
            .is_some_and(|c| w.hostile.contains(c))
    };
    let mut out = Vec::new();
    let mut ids: Vec<StateId> = w.states.keys().copied().collect();
    ids.sort_unstable();
    for s in ids {
        let st = &w.states[&s];
        if me.is_none() || st.owner.as_deref() != me {
            continue;
        }
        let near = w.adj.get(&s).into_iter().flatten().any(hostile_held);
        if st.controller.as_deref() == me {
            let manned = w.divs.iter().any(|d| d.state == Some(s));
            if near && !manned {
                out.push(("undefended", s));
            }
        } else if hostile_held(&s) && w.adj.get(&s).into_iter().flatten().any(|n| w.is_own(*n)) {
            out.push(("lost", s));
        }
    }
    out
}

/// The answers to this hour's events. `seen`: when each event was first seen (kept by the lane;
/// the reaction time is the hours from it to the first order); `op_running`: a land operation
/// runs (the holds of war fronts are then its business).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn answer(
    w: &World,
    m: &FrontModel,
    a: &Allocation,
    claims: &BTreeMap<String, (String, String)>,
    op_running: bool,
    p: &DefendParams,
    seen: &mut BTreeMap<(String, StateId), GameHour>,
    hour: GameHour,
) -> Answer {
    answer_with(
        w,
        m,
        a,
        claims,
        op_running,
        p,
        seen,
        hour,
        &[],
        &BTreeSet::new(),
    )
}

/// [`answer`] with fallback lines to man: `fallback` holds the states of each fallback line whose
/// own army the emit guard keeps out (its group's plan stands); the line's empty states (at most
/// `fallback_max` a line, nearest the front first as given) are walled by claimed divisions,
/// which the guard passes like a pocket's.
///
/// The allocation's holds are delivered here: `due` names the countries a declaration is due
/// against (the land operations' enemies, the next dated declaration's targets). An own border
/// state facing one of them, or an enemy at war, that the allocation holds with divisions standing
/// elsewhere and that has no own division is a `hold` event: its holders go, whatever army they
/// stand in (a hold on paper while the operation's armies keep them lost three border states the
/// hour a war began); the allocation never gives a hold to a division with a front task, so a
/// hold never draws from a group plan's front. A hold no division can deliver is reported short with a
/// fault row, and a state next to the enemy empty for a game day raises one too.
#[allow(clippy::too_many_arguments)]
pub fn answer_with(
    w: &World,
    m: &FrontModel,
    a: &Allocation,
    claims: &BTreeMap<String, (String, String)>,
    op_running: bool,
    p: &DefendParams,
    seen: &mut BTreeMap<(String, StateId), GameHour>,
    hour: GameHour,
    fallback: &[Vec<StateId>],
    due: &BTreeSet<String>,
) -> Answer {
    let mut out = Answer::default();
    let mut evs = events(w);
    // the divisions each own state is held with (the allocation's holds of its segments), and
    // those that attack from it: an attacker stands on the state it attacks from, so an empty
    // state it is given is manned by it first (a border beside an attacking group stood empty
    // two days while the allocation's attackers from it waited one state behind); only the
    // holds set how many a state wants
    let mut holders: BTreeMap<StateId, BTreeSet<&str>> = BTreeMap::new();
    let mut attackers: BTreeMap<StateId, BTreeSet<&str>> = BTreeMap::new();
    for (d, t) in &a.task {
        if let Task::Attack(k) = t {
            if let Some(i) = m.by_key.get(k) {
                attackers
                    .entry(m.segments[*i].own_state)
                    .or_default()
                    .insert(d.as_str());
            }
        }
        if let Task::Hold(k) = t {
            if let Some(i) = m.by_key.get(k) {
                holders
                    .entry(m.segments[*i].own_state)
                    .or_default()
                    .insert(d.as_str());
            }
        }
    }
    let me = w.player.as_deref();
    for sg in m
        .segments
        .iter()
        .filter(|sg| sg.relation == Relation::War || due.contains(&sg.tag))
    {
        let s = sg.own_state;
        let ours = w.states.get(&s).is_some_and(|x| {
            me.is_some() && x.owner.as_deref() == me && x.controller.as_deref() == me
        });
        if ours
            && holders.contains_key(&s)
            && !w.divs.iter().any(|d| d.state == Some(s))
            && !evs.iter().any(|(_, x)| *x == s)
        {
            evs.push(("hold", s));
        }
    }
    for line in fallback {
        let empty = line
            .iter()
            .copied()
            .filter(|s| w.is_own(*s) && !w.divs.iter().any(|d| d.state == Some(*s)));
        for s in empty.take(p.fallback_max) {
            if !evs.iter().any(|(_, x)| *x == s) {
                evs.push(("fallback", s));
            }
        }
    }
    let live: BTreeSet<(String, StateId)> = evs.iter().map(|(k, s)| (k.to_string(), *s)).collect();
    seen.retain(|k, _| live.contains(k));
    if evs.is_empty() {
        return out;
    }
    // the pool by tier: 0 no task or a reserve, 1 a peaceful border's screen, 2 a war front's
    // hold (only with no operation running); a division the allocation holds on the event's own
    // state comes first for it, whatever its tier (`holders`)
    let peace = |seg: &str| {
        m.by_key
            .get(seg)
            .is_some_and(|i| m.segments[*i].relation == Relation::Peace)
    };
    // ONE OWNER OF THE FRONT'S DIVISIONS (a campaign game: 39 defence moves out of the attacking
    // group in two weeks took its front from 60 to 21 divisions for 170 days): a division with a
    // front task (the allocation's task map, claimed by an operation or not) answers only an event
    // on its own group front's states, after every free division; anywhere else it is kept
    let mut front_of: BTreeMap<usize, BTreeSet<StateId>> = BTreeMap::new();
    let mut front_states: BTreeMap<&str, BTreeSet<StateId>> = BTreeMap::new();
    for (d, (g, _)) in &a.front {
        let Some(&i) = w.div_index.get(d) else {
            continue;
        };
        let st = front_states
            .entry(g.as_str())
            .or_insert_with(|| super::alloc::front_states(w, g))
            .clone();
        front_of.insert(i, st);
    }
    // AN ATTACK THAT IS NOT FIGHTING SPARES DIVISIONS (a campaign: two own states next to an
    // enemy at war fell without a battle while 153 divisions stood in the fronts of attacks that
    // waited in Prepare): with no operation running, a front division whose army has no division
    // in battle answers a state at war off its own front, after every other division
    let army_fighting = |i: usize| {
        w.divs[i]
            .army
            .as_deref()
            .and_then(|a| w.army_index.get(a))
            .is_some_and(|ai| w.armies[*ai].divs.iter().any(|x| w.divs[*x].in_combat))
    };
    let spare_front = |i: usize| !op_running && !army_fighting(i);
    // what a state holds over what its borders need: only that is spared from an attack
    let mut surplus: BTreeMap<StateId, usize> = BTreeMap::new();
    for d in &w.divs {
        if let Some(st) = d.state {
            *surplus.entry(st).or_default() += 1;
        }
    }
    for (st, n) in surplus.iter_mut() {
        let need: usize = m
            .by_state
            .get(st)
            .into_iter()
            .flatten()
            .map(|i| m.segments[*i].need)
            .sum();
        *n = n.saturating_sub(need);
    }
    let mut attack_of: BTreeSet<usize> = BTreeSet::new();
    let mut pool: Vec<(u8, usize)> = Vec::new();
    for (i, d) in w.divs.iter().enumerate() {
        if d.in_combat || d.org < p.min_org || d.state.is_none() {
            continue;
        }
        if front_of.contains_key(&i) {
            pool.push((3, i));
            continue;
        }
        if claims.contains_key(&d.id) {
            continue;
        }
        let tier = match a.task.get(&d.id) {
            None | Some(Task::Reserve(_)) => 1,
            Some(Task::Hold(s)) if peace(s) => 2,
            Some(Task::Hold(_)) if !op_running => 3,
            Some(Task::Hold(_)) => u8::MAX,
            // an attack's division not fighting: spared like a front's, last (below)
            Some(Task::Attack(_)) if spare_front(i) => {
                attack_of.insert(i);
                5
            }
            // an attack's division with an operation running: only to the state it attacks from
            Some(Task::Attack(_)) => u8::MAX,
            _ => continue,
        };
        pool.push((tier, i));
    }
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut hops = Hops::new(w);
    for (kind, s) in evs {
        let first = *seen.entry((kind.to_string(), s)).or_insert(hour);
        let Some(prov) = w.state_provs.get(&s).and_then(|v| v.first().copied()) else {
            out.records.push(json!({"kind": "defence_answer", "hour": hour, "event": kind, "state": s, "chosen": "none",
                "reason": "no province of the state is known (province graph not read)"}));
            continue;
        };
        let enemy_near: f64 = w
            .adj
            .get(&s)
            .into_iter()
            .flatten()
            .filter_map(|n| w.states.get(n))
            .filter(|x| {
                x.controller
                    .as_deref()
                    .is_some_and(|c| w.hostile.contains(c))
            })
            .filter_map(|x| x.enemy_divs)
            .sum();
        // the divisions the allocation holds this state with (its own number: never fewer go)
        let held = holders.get(&s).map_or(0, |h| h.len());
        let want = match kind {
            "undefended" => ((enemy_near / 2.0).ceil() as usize)
                .clamp(1, p.guard_max.max(1))
                .max(held),
            "hold" => held,
            "fallback" => 1,
            _ => ((w.states.get(&s).and_then(|x| x.enemy_divs).unwrap_or(1.0) * 2.0).ceil()
                as usize)
                .clamp(1, p.retake_max.max(1)),
        };
        let dist = hops.from(s).clone();
        // only divisions that can march there: over land no other country controls (a war bed:
        // 26 divisions of the western cover sent to hold an exclave walked the whole war); an
        // unread map or no known path is not a cut (alloc::Hops::cut_off)
        // and never a division a cut-off stretch keeps, for a state outside that stretch (a war
        // bed: the one division standing in an exclave was named 692 times to hold a border on
        // the other side; the stretch guard dropped every order and the border stood empty)
        let cut: HashSet<usize> = pool
            .iter()
            .map(|(_, i)| *i)
            .filter(|i| {
                hops.cut_off(w.divs[*i].state, s)
                    || p.stretch
                        .get(&w.divs[*i].id)
                        .is_some_and(|st| !st.contains(&s))
            })
            .collect();
        let by_stretch = pool
            .iter()
            .filter(|(_, i)| {
                p.stretch
                    .get(&w.divs[*i].id)
                    .is_some_and(|st| !st.contains(&s))
            })
            .count();
        // AN ANSWER IS ONLY WHAT CAN BE ORDERED (a live campaign: 21 divisions of no army were
        // named to man a state at war three times; no order ever reached them and the state fell):
        // a division outside every army is not a candidate (the layout folds it into one)
        let no_army = pool
            .iter()
            .filter(|(_, i)| !used.contains(i) && w.divs[*i].army.is_none())
            .count();
        let failed = pool
            .iter()
            .filter(|(_, i)| !used.contains(i) && p.failed.contains(&w.divs[*i].id))
            .count();
        let at_war = w
            .adj
            .get(&s)
            .into_iter()
            .flatten()
            .filter_map(|n| w.states.get(n))
            .any(|x| {
                x.controller
                    .as_deref()
                    .is_some_and(|c| w.enemies.contains(c))
            })
            || m.by_state
                .get(&s)
                .into_iter()
                .flatten()
                .any(|i| m.segments[*i].relation == Relation::War);
        let mut cands: Vec<(u8, u32, usize)> = pool
            .iter()
            .filter(|(_, i)| !used.contains(i))
            .filter(|(_, i)| w.divs[*i].army.is_some())
            .filter(|(_, i)| !p.failed.contains(&w.divs[*i].id))
            .filter(|(_, i)| !cut.contains(i))
            .filter_map(|(t, i)| match front_of.get(i) {
                None if attack_of.contains(i) => (at_war && kind != "fallback").then_some((4, *i)),
                None => Some((*t, *i)),
                Some(st) if st.contains(&s) => Some((*t, *i)),
                // off its own front: only a state at war, only from an attack not fighting, last
                Some(_) if at_war && kind != "fallback" && spare_front(*i) => Some((4, *i)),
                Some(_) => None,
            })
            .map(|(t, i)| {
                (
                    if [&holders, &attackers].iter().any(|by| {
                        by.get(&s)
                            .is_some_and(|h| h.contains(w.divs[i].id.as_str()))
                    }) {
                        0
                    } else {
                        t
                    },
                    i,
                )
            })
            // a war front's hold with an operation running goes only to its own state; a hold
            // event takes the state's holders first and, where they cannot go, the nearest others
            .filter(|(t, _)| *t < u8::MAX)
            .filter_map(|(t, i)| Some((t, *dist.get(&w.divs[i].state?)?, i)))
            // a fallback line behind a front is never manned from that front's holds
            .filter(|(t, _, _)| kind != "fallback" || *t < 3)
            .collect();
        // the front divisions near the state that stay on their own front (the loser of the
        // arbitration is named in the row)
        let kept_front = pool
            .iter()
            .filter(|(_, i)| {
                !used.contains(i)
                    && front_of.get(i).is_some_and(|st| !st.contains(&s))
                    && !(at_war && spare_front(*i))
            })
            .filter(|(_, i)| {
                w.divs[*i]
                    .state
                    .and_then(|x| dist.get(&x))
                    .is_some_and(|h| *h <= 1)
            })
            .count();
        cands.sort_by(|x, y| (x.0, x.1, &w.divs[x.2].id).cmp(&(y.0, y.1, &w.divs[y.2].id)));
        // an attack spares only what its state holds over its borders' need; only the divisions
        // that go spend it (a state beside two events: the first one's unchosen candidates spent
        // the whole surplus and the lost state next to it was never retaken)
        let mut left = surplus.clone();
        cands.retain(|c| {
            if c.0 != 4 {
                return true;
            }
            match w.divs[c.2].state.and_then(|st| left.get_mut(&st)) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    true
                }
                _ => false,
            }
        });
        cands.truncate(want);
        for c in cands.iter().filter(|c| c.0 == 4) {
            if let Some(n) = w.divs[c.2].state.and_then(|st| surplus.get_mut(&st)) {
                *n = n.saturating_sub(1);
            }
        }
        // A SHORT ANSWER WITH DIVISIONS OF NO ARMY NEAR IS A FAULT THE SAME HOUR, and those
        // divisions are folded into an army at once (the lane's layout step, past its daily
        // creation limit): next hour they can be ordered
        if cands.len() < want {
            let near: Vec<usize> = pool
                .iter()
                .map(|(_, i)| *i)
                .filter(|i| !used.contains(i) && w.divs[*i].army.is_none() && !cut.contains(i))
                .filter(|i| {
                    w.divs[*i]
                        .state
                        .and_then(|x| dist.get(&x))
                        .is_some_and(|h| *h <= 1)
                })
                .collect();
            if !near.is_empty() {
                let at: std::collections::BTreeSet<StateId> =
                    near.iter().filter_map(|i| w.divs[*i].state).collect();
                out.fold_now.extend(at.iter().copied());
                out.records.push(json!({"kind": "fault", "fault": "defence_without_army", "code": "defence_without_army", "hour": hour, "event": kind, "chosen": "fold_now",
                    "state": s, "want": want, "candidates": cands.len(), "without_army": near.len(), "fold_states": at,
                    "divisions": near.iter().take(12).map(|i| w.divs[*i].id.clone()).collect::<Vec<_>>(),
                    "reason": "the answer is short while divisions of no army stand next to the state: they cannot be ordered until folded into an army, which the layout does this hour"}));
            }
        }
        // a state next to the enemy empty for a game day is a fault (the answer is not reaching it)
        if kind == "undefended" && hour - first >= DAY && !w.divs.iter().any(|d| d.state == Some(s))
        {
            out.records.push(json!({"kind": "fault", "fault": "border_state_empty", "code": "border_state_empty", "hour": hour, "event": "undefended_day", "chosen": "fault",
                "state": s, "since": first, "held": held, "candidates": cands.len(), "without_army": no_army,
                "reason": "an own state next to an enemy at war stood with no own division for a game day"}));
        }
        if cands.is_empty() && kind == "hold" {
            out.records.push(json!({"kind": "fault", "fault": "hold_not_delivered", "code": "hold_not_delivered", "hour": hour, "event": kind, "chosen": "short",
                "state": s, "since": first, "short": want, "stretch_kept": by_stretch,
                "reason": "the allocation holds this border state but none of its holders can go (in combat, claimed, worn out, cut off or kept by a cut-off stretch): the stretch is short"}));
            continue;
        }
        if cands.is_empty() {
            out.records.push(json!({"kind": "defence_answer", "hour": hour, "event": kind, "state": s, "chosen": "deferred", "want": want, "kept_front": kept_front,
                "reason": if op_running { "no division the running operation does not need stands near: the offensive is worth more than drawing from it" } else { "no free division stands near" }}));
            continue;
        }
        let ids: Vec<String> = cands.iter().map(|c| w.divs[c.2].id.clone()).collect();
        // A LOST STATE IS RETAKEN WITH THE FORCE IT NEEDS (a campaign: a lost state's retake
        // waited a week for a division next to it): divisions further away march to the own
        // state beside it nearest to them and attack from there
        let stage = |from: Option<StateId>| -> Option<u32> {
            let near = Hops::new(w).from(from?).clone();
            w.adj
                .get(&s)
                .into_iter()
                .flatten()
                .filter(|n| w.is_own(**n))
                .filter_map(|n| Some((*near.get(n)?, *n)))
                .min()
                .and_then(|(_, n)| w.state_provs.get(&n)?.first().copied())
        };
        let mut staged = 0usize;
        for c in &cands {
            used.insert(c.2);
            let d = &w.divs[c.2];
            let it = match kind {
                "lost" if c.1 > 1 => match stage(d.state) {
                    Some(at) => {
                        staged += 1;
                        Intent::Wall { at }
                    }
                    None => Intent::Close { to: prov },
                },
                "lost" => Intent::Close { to: prov },
                _ => Intent::Wall { at: prov },
            };
            out.intents.insert(
                d.id.clone(),
                (
                    it,
                    format!(
                        "defend:{}:{s}",
                        match kind {
                            "lost" => "retake",
                            "fallback" => "fallback",
                            _ => "guard",
                        }
                    ),
                ),
            );
        }
        out.records.push(json!({"kind": "defence_answer", "hour": hour, "event": kind, "state": s, "chosen": if kind == "lost" { "retake" } else { "man" },
            "divisions": ids, "want": want, "reaction_hours": hour - first, "province_id": prov,
            "held": held, "kept_front": kept_front, "went_around": failed, "stretch_kept": by_stretch, "staged": staged, "at_war": at_war,
            "source": cands.iter().map(|c| match a.task.get(&w.divs[c.2].id) { _ if c.0 == 4 => "spare_attack", Some(Task::Front(..)) => "front", Some(Task::Op(..)) => "operation", Some(Task::Hold(_)) => "hold", Some(Task::Attack(_)) => "attack", Some(Task::Reserve(_)) => "reserve", None => "none" }).collect::<Vec<_>>(),
            "reason": "the state's own holders first, then the nearest of the least needed divisions (free or reserve, then peaceful screens, then war holds with no operation running) go the same hour"}));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::alloc::{allocate, AllocParams};
    use crate::exec_units::front::FrontParams;
    use crate::exec_units::odds::GroundRules;
    use crate::exec_units::synth;
    use crate::exec_units::world::TemplateBook;

    /// THE GAME-5 PATTERN (a campaign game lost Poland's 190 days this way): an attacking group's
    /// front (8 divisions on state 1, across from the enemy) and two own border states (2, 3) the
    /// enemy is next to with nobody in them, for many hours. The front keeps every one of its
    /// divisions; the border is held by the free divisions behind it, and with none free it is
    /// reported short (a deferred row naming the front divisions kept), never stripped from the
    /// front. An operation's intent on a division outranks the defence's, the loser a row.
    #[test]
    fn an_attacking_group_under_defence_events_keeps_its_front() {
        use crate::exec_units::alloc::{front_tasks, Task};
        use crate::exec_units::control::Arbiter;
        use crate::exec_units::world::{Group, PlanOrder};
        let build = |free: usize| {
            let mut w = synth::two_borders(
                &[(1, 8), (2, 0), (3, 0), (4, free)],
                &[(11, "E", Some(4.0))],
                &[
                    (1, 11),
                    (2, 11),
                    (3, 11),
                    (1, 2),
                    (1, 3),
                    (4, 2),
                    (4, 3),
                    (4, 1),
                ],
            );
            for (s, p) in [(1, 100), (2, 200), (3, 300), (4, 400), (11, 1100)] {
                w.state_provs.insert(s, vec![p]);
            }
            let ids: Vec<String> = (0..8).map(|k| format!("d1-{k}")).collect();
            w.groups.push(Group {
                name: "G".into(),
                orders: vec![PlanOrder {
                    id: 10,
                    kind: "front".into(),
                    states: vec![1],
                    division_ids: ids,
                    ..Default::default()
                }],
                ..Default::default()
            });
            w
        };
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        for free in [3usize, 0] {
            let w = build(free);
            let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
            let ap = AllocParams {
                front: front_tasks(&w, &BTreeMap::new()),
                ..AllocParams::default()
            };
            // the operation claims its group (role `group`), as ops::outputs does
            let claims: BTreeMap<String, (String, String)> = ap
                .front
                .keys()
                .map(|d| (d.clone(), ("op".to_string(), "group".to_string())))
                .collect();
            let a = allocate(&w, &m, &fp, &gr, &ap, &claims, None, 5);
            let mut seen = BTreeMap::new();
            let mut front_moves = 0;
            let mut guarded = BTreeSet::new();
            let mut short = 0;
            for hour in 5..5 + 48 {
                let ans = answer_with(
                    &w,
                    &m,
                    &a,
                    &claims,
                    true,
                    &DefendParams::default(),
                    &mut seen,
                    hour,
                    &[],
                    &BTreeSet::new(),
                );
                let mut arb = Arbiter::default();
                arb.offer(ans.intents.clone(), "defence", &a, hour);
                front_moves += arb
                    .intents
                    .keys()
                    .filter(|d| a.front.contains_key(*d))
                    .count();
                for (_, c) in arb.intents.values() {
                    guarded.insert(c.clone());
                }
                short += ans
                    .records
                    .iter()
                    .filter(|r| {
                        r["chosen"] == "deferred" && r["kept_front"].as_u64().unwrap_or(0) > 0
                    })
                    .count();
            }
            assert_eq!(
                front_moves, 0,
                "free {free}: no division of the attacking front is drawn for another state"
            );
            if free > 0 {
                assert!(
                    guarded.contains("defend:guard:2") && guarded.contains("defend:guard:3"),
                    "free {free}: {guarded:?}"
                );
            } else {
                assert!(short > 0, "with nothing free the border is reported short");
            }
            // an operation's order on a division the defence also wants: the operation keeps it
            let mut arb = Arbiter::default();
            let d = "d1-0".to_string();
            let mut def = OpIntents::new();
            def.insert(
                d.clone(),
                (Intent::Wall { at: 200 }, "defend:guard:2".into()),
            );
            let mut op = OpIntents::new();
            op.insert(d.clone(), (Intent::Close { to: 1100 }, "op:axis".into()));
            arb.offer(def, "defence", &a, 5);
            arb.offer(op, "operation", &a, 5);
            assert_eq!(arb.intents[&d].1, "op:axis");
            assert!(
                arb.rows.iter().any(|r| r["chosen"] == "operation"
                    && r["lost"] == "defence"
                    && r["division"] == "d1-0"),
                "{:?}",
                arb.rows
            );
            assert!(matches!(a.task.get(&d), Some(Task::Op(..))));
        }
    }

    /// A front division answers an event on its own front's states (it stands there already).
    #[test]
    fn a_front_division_answers_only_on_its_own_front() {
        use crate::exec_units::alloc::front_tasks;
        use crate::exec_units::world::{Group, PlanOrder};
        let mut w = synth::two_borders(
            &[(1, 4), (2, 0)],
            &[(11, "E", Some(2.0))],
            &[(1, 11), (2, 11), (1, 2)],
        );
        for (s, p) in [(1, 100), (2, 200), (11, 1100)] {
            w.state_provs.insert(s, vec![p]);
        }
        let ids: Vec<String> = (0..4).map(|k| format!("d1-{k}")).collect();
        for states in [vec![1u32], vec![1, 2]] {
            let mut w = w.clone();
            w.groups.push(Group {
                name: "G".into(),
                orders: vec![PlanOrder {
                    id: 10,
                    kind: "front".into(),
                    states: states.clone(),
                    division_ids: ids.clone(),
                    ..Default::default()
                }],
                ..Default::default()
            });
            let fp = FrontParams::default();
            let gr = GroundRules::vanilla();
            let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
            let ap = AllocParams {
                front: front_tasks(&w, &BTreeMap::new()),
                ..AllocParams::default()
            };
            let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 5);
            // (with an operation running: an attack not fighting spares its surplus otherwise,
            // an_attack_not_fighting_spares_divisions_for_a_state_at_war)
            let ans = answer(
                &w,
                &m,
                &a,
                &BTreeMap::new(),
                true,
                &DefendParams::default(),
                &mut BTreeMap::new(),
                5,
            );
            let went = ans.intents.values().any(|(_, c)| c == "defend:guard:2");
            assert_eq!(
                went,
                states.contains(&2),
                "front states {states:?}: {:?}",
                ans.records
            );
        }
    }

    /// Cut from a live war's rows: own states lost by day 6 and undefended states the alert named
    /// were never answered. Each event gets an order in the same hour, nearest first; claimed
    /// divisions never go.
    #[test]
    fn an_undefended_and_a_lost_state_are_answered_the_same_hour() {
        let mut w = synth::two_borders(
            &[(1, 6), (2, 0), (3, 0)],
            &[(11, "E", Some(2.0))],
            &[(1, 11), (2, 11), (1, 2), (1, 3), (3, 11)],
        );
        for (s, p) in [(1, 100), (2, 200), (3, 300), (11, 1100)] {
            w.state_provs.insert(s, vec![p]);
        }
        // state 3 is ours by ownership and the enemy holds it
        w.states.get_mut(&3).unwrap().controller = Some("E".into());
        w.states.get_mut(&3).unwrap().enemy_divs = Some(1.0);
        let ev = events(&w);
        assert!(
            ev.contains(&("undefended", 2)) && ev.contains(&("lost", 3)),
            "{ev:?}"
        );
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let a = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            5,
        );
        let mut claims = BTreeMap::new();
        claims.insert("d1-0".to_string(), ("op".to_string(), "axis".to_string()));
        let mut seen = BTreeMap::new();
        let mut ans = answer(
            &w,
            &m,
            &a,
            &claims,
            false,
            &DefendParams::default(),
            &mut seen,
            5,
        );
        assert!(
            ans.intents
                .values()
                .any(|(i, c)| matches!(i, Intent::Wall { at: 200 }) && c == "defend:guard:2"),
            "{:?}",
            ans.records
        );
        assert!(
            ans.intents
                .values()
                .any(|(i, c)| matches!(i, Intent::Close { to: 300 }) && c == "defend:retake:3"),
            "{:?}",
            ans.records
        );
        assert!(
            !ans.intents.contains_key("d1-0"),
            "a claimed division never goes"
        );
        assert!(ans
            .records
            .iter()
            .all(|r| r["reaction_hours"] == 0 || r["chosen"] == "deferred"));
        // an hour later the event stands: the reaction is counted from its first sight
        ans = answer(
            &w,
            &m,
            &a,
            &claims,
            false,
            &DefendParams::default(),
            &mut seen,
            6,
        );
        assert!(ans.records.iter().any(|r| r["reaction_hours"] == 1));
        // the recorded West (D:69715: 21 divisions of no army named to man Hessen, no order
        // reached them): divisions outside every army are never the answer
        for d in w.divs.iter_mut() {
            d.army = None;
        }
        let ans = answer(
            &w,
            &m,
            &a,
            &claims,
            false,
            &DefendParams::default(),
            &mut seen,
            7,
        );
        assert!(ans.intents.is_empty(), "{:?}", ans.intents);
        // ...and the state is not left with no answer: the same hour a fault names them and the
        // states they stand in are folded into an army at once
        assert!(
            ans.records
                .iter()
                .any(|r| r["fault"] == "defence_without_army"
                    && r["without_army"].as_u64() > Some(0)),
            "{:?}",
            ans.records
        );
        assert!(ans.fold_now.contains(&1), "{:?}", ans.fold_now);
    }

    /// Cut from a lost campaign: the province graph is asked once per new state and kept by the
    /// lane, so on every later hour the picture carries no graph; 1028 of 1028 defence answers
    /// chose nothing ("province graph not read") while the Rhine states fell. The world of a later
    /// hour, given the kept graph, answers with a province.
    #[test]
    fn a_graph_read_an_hour_earlier_still_gives_the_answer_a_province() {
        use crate::exec_units::core_draft::Picture;
        use crate::exec_units::lane::UnitsLane;
        use serde_json::json;
        let mut w = synth::two_borders(
            &[(1, 6), (2, 0), (3, 0)],
            &[(11, "E", Some(2.0))],
            &[(1, 11), (2, 11), (1, 2), (1, 3), (3, 11)],
        );
        w.states.get_mut(&3).unwrap().controller = Some("E".into());
        w.states.get_mut(&3).unwrap().enemy_divs = Some(1.0);
        let rows: Vec<_> = [
            (100, 1, vec![200, 300, 1100]),
            (200, 2, vec![100, 1100]),
            (300, 3, vec![100, 1100]),
            (1100, 11, vec![100, 200, 300]),
        ]
        .into_iter()
        .map(
            |(p, s, n)| json!({"province": p, "state_id": s, "neighbours": n, "terrain": "plains"}),
        )
        .collect();
        let mut lane = UnitsLane::default();
        let earlier = Picture::from_bodies(
            4,
            &[],
            &[(
                "hoi4_province_graph",
                json!({"states": [1, 2, 3, 11]}),
                json!({"provinces": rows}),
            )],
        );
        lane.reads_made(&earlier);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let a = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            5,
        );
        // this hour's picture has no graph: without the kept rows nothing is chosen (the fault)
        let before = answer(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            false,
            &DefendParams::default(),
            &mut BTreeMap::new(),
            5,
        );
        assert!(
            before.intents.is_empty() && before.records.iter().all(|r| r["chosen"] == "none"),
            "{:?}",
            before.records
        );
        w.add_kept_graph(&lane.mem.graph_rows);
        assert_eq!(w.state_provs.get(&2), Some(&vec![200]));
        let ans = answer(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            false,
            &DefendParams::default(),
            &mut BTreeMap::new(),
            5,
        );
        assert!(
            ans.intents
                .values()
                .any(|(i, c)| matches!(i, Intent::Wall { at: 200 }) && c == "defend:guard:2"),
            "{:?}",
            ans.records
        );
        assert!(
            ans.intents
                .values()
                .any(|(i, c)| matches!(i, Intent::Close { to: 300 }) && c == "defend:retake:3"),
            "{:?}",
            ans.records
        );
        // a second call adds nothing twice
        w.add_kept_graph(&lane.mem.graph_rows);
        assert_eq!(w.state_provs.get(&2), Some(&vec![200]));
    }

    /// Cut from a lost campaign: the allocation held three border states facing a new enemy
    /// with divisions standing in the operation's armies elsewhere (moved 0), and nothing ordered
    /// them there; the war began with the states empty. The holders go to their state, with an
    /// operation running and before the declaration (a due target); a hold none can deliver is
    /// short with a fault row; a state next to the enemy empty for a day raises a fault row.
    #[test]
    fn a_hold_is_delivered_by_its_holders_or_reported_short() {
        let mut w = synth::two_borders(
            &[(1, 4), (2, 0), (3, 0)],
            &[(11, "E", Some(2.0)), (12, "NX", Some(3.0))],
            &[(1, 11), (1, 2), (2, 11), (1, 3), (3, 12)],
        );
        for (s, p) in [(1, 100), (2, 200), (3, 300), (11, 1100), (12, 1200)] {
            w.state_provs.insert(s, vec![p]);
        }
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        assert!(
            m.by_key.contains_key("2:E") && m.by_key.contains_key("3:NX"),
            "{:?}",
            m.by_key.keys().collect::<Vec<_>>()
        );
        let mut a = Allocation::default();
        for (d, k) in [
            ("d1-0", "2:E"),
            ("d1-1", "3:NX"),
            ("d1-2", "1:E"),
            ("d1-3", "1:E"),
        ] {
            a.task.insert(d.into(), Task::Hold(k.into()));
        }
        let p = DefendParams::default();
        let wall = |ans: &Answer, d: &str| ans.intents.get(d).map(|(i, c)| (i.clone(), c.clone()));
        // at war, an operation running: the state's own holder goes; the front's other holds stay
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &p,
            &mut BTreeMap::new(),
            5,
            &[],
            &BTreeSet::new(),
        );
        assert_eq!(
            wall(&ans, "d1-0"),
            Some((Intent::Wall { at: 200 }, "defend:guard:2".to_string())),
            "{:?}",
            ans.records
        );
        assert!(
            !ans.intents.contains_key("d1-2") && !ans.intents.contains_key("d1-3"),
            "{:?}",
            ans.intents
        );
        assert!(
            !ans.intents.contains_key("d1-1"),
            "a peaceful border with no declaration due is not moved to"
        );
        // a declaration due against the neighbour: its border state's holder goes before the war
        let due: BTreeSet<String> = ["NX".to_string()].into();
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &p,
            &mut BTreeMap::new(),
            5,
            &[],
            &due,
        );
        assert_eq!(
            wall(&ans, "d1-1"),
            Some((Intent::Wall { at: 300 }, "defend:guard:3".to_string())),
            "{:?}",
            ans.records
        );
        assert!(
            ans.records
                .iter()
                .any(|r| r["event"] == "hold" && r["chosen"] == "man" && r["held"] == 1),
            "{:?}",
            ans.records
        );
        // its holder kept by a cut-off stretch elsewhere: never named for this border (the guard would
        // drop the order); the hold is short and the row says why. Inside its stretch it answers.
        let mut ps = DefendParams::default();
        ps.stretch.insert("d1-1".into(), [11].into());
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &ps,
            &mut BTreeMap::new(),
            5,
            &[],
            &due,
        );
        assert!(!ans.intents.contains_key("d1-1"), "{:?}", ans.intents);
        assert!(
            ans.records
                .iter()
                .any(|r| r["fault"] == "hold_not_delivered"
                    && r["state"] == 3
                    && r["stretch_kept"] == 1),
            "{:?}",
            ans.records
        );
        ps.stretch.insert("d1-1".into(), [3, 11].into());
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &ps,
            &mut BTreeMap::new(),
            5,
            &[],
            &due,
        );
        assert_eq!(
            wall(&ans, "d1-1"),
            Some((Intent::Wall { at: 300 }, "defend:guard:3".to_string())),
            "{:?}",
            ans.records
        );
        // its holder in combat: the hold is short, a fault row says so
        let i = w.div_index["d1-1"];
        w.divs[i].in_combat = true;
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &p,
            &mut BTreeMap::new(),
            5,
            &[],
            &due,
        );
        assert!(
            ans.records
                .iter()
                .any(|r| r["fault"] == "hold_not_delivered" && r["state"] == 3 && r["short"] == 1),
            "{:?}",
            ans.records
        );
        // the state next to the enemy seen empty a game day ago: a fault row
        let mut seen = BTreeMap::new();
        seen.insert(("undefended".to_string(), 2), 5);
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &p,
            &mut seen,
            5 + DAY,
            &[],
            &BTreeSet::new(),
        );
        assert!(
            ans.records
                .iter()
                .any(|r| r["fault"] == "border_state_empty" && r["state"] == 2 && r["since"] == 5),
            "{:?}",
            ans.records
        );
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            true,
            &p,
            &mut BTreeMap::new(),
            5,
            &[],
            &BTreeSet::new(),
        );
        assert!(
            !ans.records.iter().any(|r| r["kind"] == "fault"),
            "no fault in the first hour: {:?}",
            ans.records
        );
    }

    /// A fallback line the group plan keeps its army from is manned by claimed divisions from
    /// behind (never the front's holds), one a state, up to fallback_max states.
    #[test]
    fn a_fallback_line_is_manned_from_behind_not_from_the_front() {
        let mut w = synth::two_borders(
            &[(1, 6), (4, 0), (5, 2), (6, 0)],
            &[(11, "E", Some(2.0))],
            &[(1, 11), (1, 4), (4, 5), (4, 6), (5, 6)],
        );
        for (s, p) in [(1, 100), (4, 400), (5, 500), (6, 600), (11, 1100)] {
            w.state_provs.insert(s, vec![p]);
        }
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let mut a = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            5,
        );
        // the two divisions behind are the reserve; the front's six hold
        for d in w.divs.iter() {
            if d.state == Some(5) {
                a.task.insert(d.id.clone(), Task::Reserve(String::new()));
            } else if d.state == Some(1) {
                a.task.insert(d.id.clone(), Task::Hold("1:E".into()));
            }
        }
        let p = DefendParams {
            fallback_max: 1,
            ..DefendParams::default()
        };
        let ans = answer_with(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            false,
            &p,
            &mut BTreeMap::new(),
            5,
            &[vec![4, 6]],
            &BTreeSet::new(),
        );
        let manned: Vec<(&String, StateId)> = ans
            .intents
            .iter()
            .filter(|(_, (_, c))| c.starts_with("defend:fallback:"))
            .map(|(d, (i, _))| {
                (
                    d,
                    match i {
                        Intent::Wall { at } => *at,
                        _ => 0,
                    },
                )
            })
            .collect();
        assert_eq!(
            manned.iter().map(|x| x.1).collect::<Vec<_>>(),
            vec![400],
            "one state of the line (fallback_max 1), walled: {:?}",
            ans.records
        );
        let d = w.divs.iter().find(|d| &d.id == manned[0].0).unwrap();
        assert_ne!(
            d.state,
            Some(1),
            "never a division of the front: {:?}",
            ans.records
        );
    }

    /// The recorded hours of the lost campaign (enemy renamed): at war on the first hour, an own
    /// border state empty, its holders four divisions of no army next to it, three ordered
    /// divisions of an army two states away.
    fn empty_border(no_army: usize, ordered: usize) -> (World, FrontModel, Allocation) {
        let mut w = synth::two_borders(
            &[(1, 0), (2, no_army), (3, ordered)],
            &[(11, "QX", Some(3.0))],
            &[(1, 11), (1, 2), (2, 3)],
        );
        for (s, p) in [(1, 100), (2, 200), (3, 300), (11, 1100)] {
            w.state_provs.insert(s, vec![p]);
        }
        for d in w.divs.iter_mut().filter(|d| d.state == Some(2)) {
            d.army = None;
        }
        let keep: Vec<usize> = w.armies[0]
            .divs
            .iter()
            .copied()
            .filter(|i| w.divs[*i].state != Some(2))
            .collect();
        w.armies[0].divs = keep;
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let a = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            60798836,
        );
        (w, m, a)
    }

    #[test]
    fn replay_0704_holders_of_no_army_are_answered_by_divisions_that_can_be_ordered() {
        let (w, m, a) = empty_border(4, 3);
        let mut seen = BTreeMap::new();
        let ans = answer(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            false,
            &DefendParams::default(),
            &mut seen,
            60798836,
        );
        let named: Vec<&String> = ans.intents.keys().collect();
        assert!(
            !named.is_empty(),
            "the empty state at war is manned: {:?}",
            ans.records
        );
        assert!(
            named.iter().all(|d| d.starts_with("d3-")),
            "only divisions of an army are named: {named:?}"
        );
        assert!(ans
            .intents
            .values()
            .all(|(i, c)| matches!(i, Intent::Wall { at: 100 }) && c == "defend:guard:1"));
    }

    #[test]
    fn an_order_not_applied_is_answered_by_other_divisions_never_repeated() {
        let (w, m, a) = empty_border(0, 4);
        let mut seen = BTreeMap::new();
        let first = answer(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            false,
            &DefendParams::default(),
            &mut seen,
            60798836,
        );
        let sent: BTreeSet<String> = first.intents.keys().take(1).cloned().collect();
        assert!(!sent.is_empty(), "{:?}", first.records);
        // the game answered those orders without effect (the lane reads it from the ledger)
        let p = DefendParams {
            failed: sent.clone(),
            ..DefendParams::default()
        };
        let next = answer(&w, &m, &a, &BTreeMap::new(), false, &p, &mut seen, 60798841);
        assert!(
            next.intents.keys().all(|d| !sent.contains(d)),
            "never the same divisions again: {:?}",
            next.intents
        );
        assert!(
            !next.intents.is_empty(),
            "another route the next hour: {:?}",
            next.records
        );
        assert!(
            next.records.iter().any(
                |r| r["kind"] == "defence_answer" && r["went_around"].as_u64().unwrap_or(0) > 0
            ),
            "{:?}",
            next.records
        );
    }

    #[test]
    fn an_attack_not_fighting_spares_divisions_for_a_state_at_war() {
        use crate::exec_units::alloc::front_tasks;
        use crate::exec_units::world::{Group, PlanOrder};
        // an attack's front of 8 on state 4 (facing QY), an own state 1 at war with QX empty
        let build = |fighting: bool| {
            let mut w = synth::two_borders(
                &[(1, 0), (4, 8)],
                &[(11, "QX", Some(2.0)), (14, "QY", Some(2.0))],
                &[(1, 11), (4, 14), (1, 4)],
            );
            for (s, p) in [(1, 100), (4, 400), (11, 1100), (14, 1400)] {
                w.state_provs.insert(s, vec![p]);
            }
            let ids: Vec<String> = (0..8).map(|k| format!("d4-{k}")).collect();
            w.groups.push(Group {
                name: "G".into(),
                orders: vec![PlanOrder {
                    id: 10,
                    kind: "front".into(),
                    states: vec![4],
                    division_ids: ids,
                    ..Default::default()
                }],
                ..Default::default()
            });
            w.armies[0].group = Some("G".into());
            if fighting {
                w.divs[0].in_combat = true;
            }
            w
        };
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        for (fighting, running) in [(false, false), (true, false), (false, true)] {
            let w = build(fighting);
            let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
            let ap = AllocParams {
                front: front_tasks(&w, &BTreeMap::new()),
                ..AllocParams::default()
            };
            let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 60798836);
            let mut seen = BTreeMap::new();
            let ans = answer(
                &w,
                &m,
                &a,
                &BTreeMap::new(),
                running,
                &DefendParams::default(),
                &mut seen,
                60798836,
            );
            let spared = ans.records.iter().any(|r| {
                r["chosen"] == "man"
                    && r["source"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|x| x == "spare_attack"))
            });
            assert_eq!(
                spared,
                !fighting && !running,
                "fighting {fighting} running {running}: {:?}",
                ans.records
            );
        }
    }

    #[test]
    fn a_lost_state_is_retaken_from_further_away_by_way_of_the_state_beside_it() {
        // state 3 lost to QX; the only divisions stand two states away (5 - 1 - 3)
        let mut w = synth::two_borders(
            &[(1, 0), (3, 0), (5, 4)],
            &[(11, "QX", Some(1.0))],
            &[(3, 11), (1, 3), (1, 5)],
        );
        for (s, p) in [(1, 100), (3, 300), (5, 500), (11, 1100)] {
            w.state_provs.insert(s, vec![p]);
        }
        w.states.get_mut(&3).unwrap().controller = Some("QX".into());
        w.states.get_mut(&3).unwrap().enemy_divs = Some(1.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let a = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            60798883,
        );
        let mut seen = BTreeMap::new();
        let ans = answer(
            &w,
            &m,
            &a,
            &BTreeMap::new(),
            false,
            &DefendParams::default(),
            &mut seen,
            60798883,
        );
        let retake: Vec<_> = ans
            .intents
            .values()
            .filter(|(_, c)| c == "defend:retake:3")
            .collect();
        assert!(
            !retake.is_empty(),
            "never deferred for want of a division next to it: {:?}",
            ans.records
        );
        assert!(
            retake
                .iter()
                .all(|(i, _)| matches!(i, Intent::Wall { at: 100 })),
            "they march to the own state beside it: {retake:?}"
        );
    }
}
