//! THE DEFENCE ANSWERS (every hour): an own state next to hostile-held ground with no division of
//! ours in it (the wars read's `threatened_state_undefended`), and an own state the enemy now
//! holds, each get divisions the same hour: the nearest by hops of the least needed ones (no task
//! or a reserve first, then the screens of peaceful borders; the holds of a war front only while
//! no land operation runs), never a division an operation claims, one in a battle or one without
//! the organisation to march. An undefended state is manned (the divisions go and hold); a lost
//! state is retaken by an attack from next to it, valued against the offensive it would draw
//! from: while an operation runs, only the divisions it does not need go, and a retake with none
//! is a row (deferred), not a raid on the operation.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::alloc::{Allocation, Hops, Task};
use super::control::{Intent, OpIntents};
use super::core_draft::GameHour;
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
}

impl Default for DefendParams {
    fn default() -> Self {
        DefendParams {
            guard_max: 2,
            retake_max: 4,
            min_org: 0.5,
            fallback_max: 3,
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
        }
    }
}

/// What the defence answers this hour.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub intents: OpIntents,
    pub records: Vec<Value>,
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
    answer_with(w, m, a, claims, op_running, p, seen, hour, &[])
}

/// [`answer`] with fallback lines to man: `fallback` holds the states of each fallback line whose
/// own army the emit guard keeps out (its group's plan stands); the line's empty states (at most
/// `fallback_max` a line, nearest the front first as given) are walled by claimed divisions,
/// which the guard passes like a pocket's.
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
) -> Answer {
    let mut out = Answer::default();
    let mut evs = events(w);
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
    // hold (only with no operation running)
    let peace = |seg: &str| {
        m.by_key
            .get(seg)
            .is_some_and(|i| m.segments[*i].relation == Relation::Peace)
    };
    let mut pool: Vec<(u8, usize)> = Vec::new();
    for (i, d) in w.divs.iter().enumerate() {
        if claims.contains_key(&d.id) || d.in_combat || d.org < p.min_org || d.state.is_none() {
            continue;
        }
        let tier = match a.task.get(&d.id) {
            None | Some(Task::Reserve(_)) => 0,
            Some(Task::Hold(s)) if peace(s) => 1,
            Some(Task::Hold(_)) if !op_running => 2,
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
        let want = match kind {
            "undefended" => ((enemy_near / 2.0).ceil() as usize).clamp(1, p.guard_max.max(1)),
            "fallback" => 1,
            _ => ((w.states.get(&s).and_then(|x| x.enemy_divs).unwrap_or(1.0) * 2.0).ceil()
                as usize)
                .clamp(1, p.retake_max.max(1)),
        };
        let dist = hops.from(s).clone();
        let mut cands: Vec<(u8, u32, usize)> = pool
            .iter()
            .filter(|(_, i)| !used.contains(i))
            .filter_map(|(t, i)| Some((*t, *dist.get(&w.divs[*i].state?)?, *i)))
            // a retake attacks from next to the state
            .filter(|(_, h, _)| kind != "lost" || *h <= 1)
            // a fallback line behind a front is never manned from that front's holds
            .filter(|(t, _, _)| kind != "fallback" || *t < 2)
            .collect();
        cands.sort_by(|x, y| (x.0, x.1, &w.divs[x.2].id).cmp(&(y.0, y.1, &w.divs[y.2].id)));
        cands.truncate(want);
        if cands.is_empty() {
            out.records.push(json!({"kind": "defence_answer", "hour": hour, "event": kind, "state": s, "chosen": "deferred", "want": want,
                "reason": if op_running { "no division the running operation does not need stands near: the offensive is worth more than drawing from it" } else { "no free division stands near" }}));
            continue;
        }
        let ids: Vec<String> = cands.iter().map(|c| w.divs[c.2].id.clone()).collect();
        for c in &cands {
            used.insert(c.2);
            let d = &w.divs[c.2];
            let it = if kind == "lost" {
                Intent::Close { to: prov }
            } else {
                Intent::Wall { at: prov }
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
            "reason": "the nearest of the least needed divisions (free or reserve, then peaceful screens, then war holds with no operation running) go the same hour"}));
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
}
