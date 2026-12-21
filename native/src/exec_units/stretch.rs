//! THE DISCONNECTED STRETCH: a stretch of an operation's border with no land connection through
//! our own territory to the rest of that border is kept out of the group's front and held by one
//! army outside the group with its own front there, sized by what the enemy next to it can attack
//! with (the front model's war need of its segments). It is taken before the group forms, so no
//! army ever leaves a group. (Live beds: the game spreads a group front's divisions over its whole
//! length; an exclave held 11 divisions at the war hour and 1 two days later, and was lost.)
//!
//! Connectivity is the province graph's only (`hoi4_province_graph` rows of our states, kept in
//! the lane's memory): two own states are linked when a province of one neighbours a province of
//! the other. The reads' state adjacency is not used (it links every border state of a country to
//! every other). No split is made while the graph of our states is incomplete: a row says so.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{json, Value};

use super::front::FrontModel;
use super::world::{StateId, World};

/// The province graph as read: province -> (its state, its neighbours).
pub type Graph = BTreeMap<u32, (StateId, Vec<u32>)>;

/// The holders kept: (operation, the stretch's states when chosen, army). Once chosen an army
/// holds its stretch until the stretch is reconnected or lost, or the army is gone.
pub type Kept = Vec<(String, BTreeSet<StateId>, String)>;

/// The own states with a port: a naval base (the states read's buildings, a port flag on a
/// province) or, where no base is read, a coastal province (the graph's): (with base, coastal).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ports {
    pub base: BTreeSet<StateId>,
    pub coastal: BTreeSet<StateId>,
}

impl Ports {
    /// 2 a naval base read, 1 a coast, 0 inland.
    pub fn rank(&self, s: StateId) -> u8 {
        if self.base.contains(&s) {
            2
        } else {
            u8::from(self.coastal.contains(&s))
        }
    }
}

/// Province rows of a `hoi4_province_graph` answer into the kept graph; the states with a port
/// or a coast into `ports`.
pub fn keep(graph: &mut Graph, ports: &mut Ports, body: &Value) {
    for p in body["provinces"].as_array().into_iter().flatten() {
        let (Some(id), Some(s)) = (p["province"].as_u64(), p["state_id"].as_u64()) else {
            continue;
        };
        if p["is_port"].as_bool() == Some(true) || p["naval_base"].as_f64().is_some_and(|l| l > 0.0)
        {
            ports.base.insert(s as StateId);
        }
        if p["coastal"].as_bool() == Some(true) {
            ports.coastal.insert(s as StateId);
        }
        let n: Vec<u32> = p["neighbours"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_u64().map(|v| v as u32))
            .collect();
        graph.insert(id as u32, (s as StateId, n));
    }
}

/// One stretch split off an operation's border.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    pub op: String,
    pub enemies: Vec<String>,
    pub states: BTreeSet<StateId>,
    /// the divisions its segments need at war (the front model, from the enemy next to it)
    pub need: usize,
    /// the frontage floor's figure (one division a contact province), for the record
    pub frontage_need: usize,
    /// the war need of its segments per own state
    pub need_by_state: BTreeMap<StateId, usize>,
    pub enemy_divisions: f64,
    /// the army that holds it (most divisions on it, outside any group), when one stands there
    pub army: Option<String>,
    /// the holder was chosen on an earlier read and kept
    pub kept: bool,
    pub why: String,
}

/// The state links of our own states through the province graph.
fn links(w: &World, graph: &Graph) -> BTreeMap<StateId, BTreeSet<StateId>> {
    let other = |s: StateId| {
        w.controller(s)
            .is_some_and(|c| Some(c) != w.player.as_deref())
    };
    let mut out: BTreeMap<StateId, BTreeSet<StateId>> = BTreeMap::new();
    for (s, ns) in graph.values() {
        if other(*s) {
            continue;
        }
        for n in ns {
            if let Some((t, _)) = graph.get(n) {
                if t != s && !other(*t) {
                    out.entry(*s).or_default().insert(*t);
                    out.entry(*t).or_default().insert(*s);
                }
            }
        }
    }
    out
}

/// The stretches of one operation's border (own states facing `enemies`) with no land link
/// through our territory to its main part (the part with the most border states, then the most
/// own divisions on them). `own_read`: every own state the states read listed; the split is made
/// only when each of them, and each border state, is in the graph. Err(why) when no split can be
/// judged.
pub fn split(
    w: &World,
    m: &FrontModel,
    graph: &Graph,
    own_read: &BTreeSet<StateId>,
    op: &str,
    enemies: &[String],
    kept: &Kept,
) -> Result<Vec<Stretch>, String> {
    let border: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|s| enemies.contains(&s.tag))
        .map(|s| s.own_state)
        .collect();
    if border.is_empty() {
        return Ok(Vec::new());
    }
    let graphed: BTreeSet<StateId> = graph.values().map(|(s, _)| *s).collect();
    if own_read.is_empty() {
        return Err("no own states read yet: the graph's completeness cannot be judged".into());
    }
    let missing: Vec<StateId> = own_read
        .union(&border)
        .filter(|s| !graphed.contains(s))
        .copied()
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the province graph of our states is incomplete: {} of {} not read",
            missing.len(),
            own_read.union(&border).count()
        ));
    }
    let l = links(w, graph);
    // components of our states that hold border states
    let mut comp: BTreeMap<StateId, usize> = BTreeMap::new();
    let mut parts: Vec<BTreeSet<StateId>> = Vec::new();
    for b in &border {
        if comp.contains_key(b) {
            continue;
        }
        let k = parts.len();
        let mut part = BTreeSet::new();
        let mut q = VecDeque::from([*b]);
        comp.insert(*b, k);
        while let Some(x) = q.pop_front() {
            if border.contains(&x) {
                part.insert(x);
            }
            for n in l.get(&x).into_iter().flatten() {
                if !comp.contains_key(n) {
                    comp.insert(*n, k);
                    q.push_back(*n);
                }
            }
        }
        parts.push(part);
    }
    if parts.len() < 2 {
        return Ok(Vec::new());
    }
    let divs_on = |part: &BTreeSet<StateId>| -> u32 {
        w.armies
            .iter()
            .map(|a| {
                a.states
                    .iter()
                    .filter(|(s, _)| part.contains(s))
                    .map(|(_, n)| *n)
                    .sum::<u32>()
            })
            .sum()
    };
    let main = (0..parts.len())
        .max_by(|a, b| {
            parts[*a]
                .len()
                .cmp(&parts[*b].len())
                .then(divs_on(&parts[*a]).cmp(&divs_on(&parts[*b])))
                .then(parts[*b].first().cmp(&parts[*a].first()))
        })
        .unwrap_or(0);
    let mut out = Vec::new();
    for (k, part) in parts.into_iter().enumerate() {
        if k == main {
            continue;
        }
        let segs: Vec<&super::front::Segment> = m
            .segments
            .iter()
            .filter(|s| enemies.contains(&s.tag) && part.contains(&s.own_state))
            .collect();
        // THE NEED IS WHAT THE ENEMY NEXT TO IT CAN ATTACK WITH: each segment's divisions by the
        // odds against the enemy read across it (the front model apportions an enemy state's
        // divisions over the segments of ours facing it, so the sum counts each once), never the
        // frontage floor (one a contact province: on a recorded bed the wars read listed every
        // enemy border state against every own one, 16 provinces a state: 32 for a stretch
        // facing 8 to 9 enemy divisions). The enemy reader's expectation beyond what is seen (its
        // reserve, concentrated) can stand at one segment at a time: it counts once, at the
        // segment where it asks most (a live bed: two segments each counted the whole reserve,
        // 81 enemy divisions "next to" a stretch facing about 11, need 92 for 24 holding, and
        // the holder never attacked)
        // (a stretch apart from the main force is out of the reserve's reach: it holds the enemy's
        // best single concentration itself, the worst case before the enemy was conserved)
        let worst_need = |s: &&super::front::Segment| s.need_by_odds_worst.max(s.need_by_odds);
        let seen_need = |s: &&super::front::Segment| s.need_by_odds_seen.min(worst_need(s));
        let lift = segs.iter().max_by_key(|s| {
            (
                worst_need(s) - seen_need(s),
                std::cmp::Reverse(s.key.clone()),
            )
        });
        let need: usize = segs.iter().map(seen_need).sum::<usize>()
            + lift.map_or(0, |s| worst_need(s) - seen_need(s));
        let frontage_need: usize = segs.iter().map(|s| s.need_if_war).sum();
        let mut need_by_state: BTreeMap<StateId, usize> = BTreeMap::new();
        for g in &segs {
            *need_by_state.entry(g.own_state).or_default() += seen_need(g);
        }
        if let Some(l) = lift {
            *need_by_state.entry(l.own_state).or_default() += worst_need(l) - seen_need(l);
        }
        // the enemy's divisions next to it as the model reads them (its share of each state
        // across), the expectation beyond the seen once
        let seen_of = |s: &&super::front::Segment| s.enemy_seen.unwrap_or(0.0);
        let enemy_divisions: f64 = segs.iter().map(seen_of).sum::<f64>()
            + segs
                .iter()
                .map(|s| (s.enemy_worst.or(s.enemy).unwrap_or(0.0) - seen_of(s)).max(0.0))
                .fold(0.0, f64::max);
        // the holder kept from an earlier read (its army still there with divisions, outside any
        // group), else the army standing on it with the most divisions there, outside any group.
        // A KEPT HOLDER PUT IN A GROUP IS KEPT NO LONGER (a war bed: the structure's day pass
        // grouped the holder three hours before the operation and its stretch were first read;
        // the sister bed's pass fell three hours after and kept it apart; the group's front then
        // spread it over the main border, nothing moved it back, and the stretch was lost): the
        // stretch gets its holder anew by the formation ladder (what stands there detached into
        // its own army, else the nearest free army)
        let held = kept
            .iter()
            .filter(|(o, states, a)| {
                o == op
                    && !states.is_disjoint(&part)
                    && w.army_index.get(a).is_some_and(|i| {
                        !w.armies[*i].divs.is_empty() && w.armies[*i].group.is_none()
                    })
            })
            .map(|(_, _, a)| a.clone())
            .next();
        let is_kept = held.is_some();
        let army = held.or_else(|| {
            w.armies
                .iter()
                .filter(|a| a.group.is_none() && !a.divs.is_empty())
                .map(|a| {
                    (
                        a.states
                            .iter()
                            .filter(|(s, _)| part.contains(s))
                            .map(|(_, n)| *n)
                            .sum::<u32>(),
                        a,
                    )
                })
                .filter(|(n, _)| *n > 0)
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.name.cmp(&a.1.name)))
                .map(|(_, a)| a.name.clone())
        });
        let why = format!(
            "states {part:?} have no land link through our territory to the rest of the border with {}: kept out of the group's front; held at war by {} (the enemy next to it: {enemy_divisions} divisions; its segments need {need})",
            enemies.join(","),
            army.as_deref().unwrap_or("no army outside a group standing there")
        );
        out.push(Stretch {
            op: op.to_string(),
            enemies: enemies.to_vec(),
            states: part,
            need,
            frontage_need,
            need_by_state,
            enemy_divisions,
            army,
            kept: is_kept,
            why,
        });
    }
    Ok(out)
}

/// The row of a stretch split off (or of a split that could not be judged).
pub fn row(s: &Stretch, hour: i64, held_divisions: u32) -> Value {
    json!({"kind": "stretch_split", "operation": s.op, "hour": hour, "states": s.states, "army": s.army, "kept": s.kept, "need": s.need, "frontage_need": s.frontage_need, "need_by_state": s.need_by_state,
        "army_divisions_there": held_divisions, "short": (s.need as i64 - held_divisions as i64).max(0),
        "enemy_divisions": s.enemy_divisions, "reason": s.why})
}

/// The holding army's size for its stretch: divisions from armies outside any group (never one
/// leaving a group), nearest first by march time, up to the war need the enemy next to it can
/// attack with and the room under its general's limit; what it cannot meet is named. The front
/// covers the whole stretch always (a thin line beats none; a state left unlined is open and gives
/// the holder no axis to attack from); when short the row ranks where the shortage weighs most.
/// A need above one commander's limit is named (a second holding army is allowed then; not built).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sizing {
    pub army: String,
    pub have: usize,
    pub limit: usize,
    /// (from army, its divisions, the slowest of them's march hours when known)
    pub transfers: Vec<(String, Vec<String>, Option<f64>)>,
    pub taken: usize,
    pub short: usize,
    pub front_states: Vec<StateId>,
    /// stretch states the front leaves (short: the line over them would break by the odds)
    pub left: Vec<StateId>,
    pub why: String,
}

/// Size the stretch's holder. `may_give`: armies that may give divisions (outside any group,
/// not kept for another task; the caller's rule); each donor keeps one division (it stays an army).
pub fn size(
    w: &World,
    st: &Stretch,
    ports: &Ports,
    may_give: impl Fn(&super::world::Army) -> bool,
) -> Option<Sizing> {
    let holder = &w.armies[*w.army_index.get(st.army.as_ref()?)?];
    let have = holder.divs.len();
    let limit = holder.limit as usize;
    let want = st.need.min(limit).saturating_sub(have);
    let mut cand: Vec<(f64, &str, usize)> = Vec::new();
    if want > 0 {
        for a in w.armies.iter().filter(|a| {
            a.name != holder.name && a.group.is_none() && a.divs.len() >= 2 && may_give(a)
        }) {
            for &i in &a.divs {
                let d = &w.divs[i];
                if d.in_combat {
                    continue;
                }
                let Some(from) = d.state else { continue };
                let h = if st.states.contains(&from) {
                    0.0
                } else {
                    st.states
                        .iter()
                        .filter_map(|b| {
                            w.reserve_hours(from, *b).or_else(|| {
                                super::march::straight_hours(w, &w.march, &w.mover, from, *b)
                            })
                        })
                        .fold(f64::MAX, f64::min)
                };
                cand.push((h, a.name.as_str(), i));
            }
        }
    }
    cand.sort_by(|x, y| {
        x.0.total_cmp(&y.0)
            .then(x.1.cmp(y.1))
            .then(w.divs[x.2].id.cmp(&w.divs[y.2].id))
    });
    let mut left: BTreeMap<&str, usize> = w
        .armies
        .iter()
        .map(|a| (a.name.as_str(), a.divs.len()))
        .collect();
    let mut by_army: BTreeMap<&str, (Vec<String>, Option<f64>)> = BTreeMap::new();
    let mut taken = 0;
    for (h, a, i) in cand {
        if taken >= want {
            break;
        }
        let l = left.get_mut(a).expect("army");
        if *l <= 1 {
            continue;
        }
        *l -= 1;
        taken += 1;
        let e = by_army.entry(a).or_default();
        e.0.push(w.divs[i].id.clone());
        if h < f64::MAX {
            e.1 = Some(e.1.map_or(h, |x: f64| x.max(h)));
        }
    }
    let total = have + taken;
    let short = st.need.saturating_sub(total);
    // THE FRONT COVERS EVERY STATE OF THE STRETCH, short or not (a live bed: a 24-division holder
    // short by the odds held a one-province front over its port state, left the other state
    // unlined, so its offensive had nothing to draw from and it stood idle 20 days): a state left
    // without a line is open to the enemy and gives the holder no axis; shortness is named and
    // fed by transfers, never answered by an uncovered state. The order below only ranks where
    // the shortage weighs most (ports, then victory points) for the row.
    let mut order: Vec<StateId> = st.states.iter().copied().collect();
    let vp = |s: &StateId| w.states.get(s).map_or(0.0, |x| x.vp);
    order.sort_by(|a, b| {
        ports
            .rank(*b)
            .cmp(&ports.rank(*a))
            .then(vp(b).total_cmp(&vp(a)))
            .then(a.cmp(b))
    });
    let front_states: Vec<StateId> = st.states.iter().copied().collect();
    let left: Vec<StateId> = Vec::new();
    let why = if short == 0 {
        format!("{} holds the stretch {:?}: {have} divisions, {taken} more from armies outside any group nearest by march, for a war need of {}", holder.name, st.states, st.need)
    } else {
        format!(
            "{} holds the stretch {:?} short by {short}: war need {} (the enemy next to it: {} divisions), {have} divisions, {taken} more from armies outside any group (general's limit {limit}); its front still covers every state of the stretch, the shortage weighs most on {:?} (ports, coasts, then victory points){}",
            holder.name, st.states, st.need, st.enemy_divisions, order,
            if st.need > limit { "; the need is above one commander's limit: a second holding army is allowed (not built)" } else { "" }
        )
    };
    let transfers = by_army
        .into_iter()
        .map(|(a, (ids, h))| (a.to_string(), ids, h))
        .collect();
    Some(Sizing {
        army: holder.name.clone(),
        have,
        limit,
        transfers,
        taken,
        short,
        front_states,
        left,
        why,
    })
}

/// The row of a holder's sizing.
pub fn sized_row(s: &Sizing, op: &str, states: &BTreeSet<StateId>, hour: i64) -> Value {
    json!({"kind": "stretch_sized", "operation": op, "hour": hour, "states": states, "army": s.army, "have": s.have, "limit": s.limit,
        "taken": s.taken, "short": s.short, "front_states": s.front_states, "left": s.left,
        "from": s.transfers.iter().map(|(a, d, h)| json!({"army": a, "divisions": d.len(), "march_hours": h})).collect::<Vec<_>>(),
        "reason": s.why})
}

/// The holders being formed: (operation, the stretch's states, the divisions ordered to form its
/// holder, the hour ordered). The army that holds them on a later read, outside any group, is the
/// holder (its name is the game's, known only then).
pub type Forming = Vec<(String, BTreeSet<StateId>, Vec<String>, i64)>;

/// How a stretch with no holder gets one (after the kept holder and an army outside any group
/// standing there, [`split`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Formation {
    /// an army outside any group now holds divisions ordered to form this stretch's holder
    Formed(String),
    /// divisions of no army stand on a state of the stretch: an army is created of them there
    Create {
        state: StateId,
        divisions: Vec<String>,
    },
    /// divisions of a group's army stand there: detached into an army of their own (the donor
    /// keeps one, it stays an army)
    Detach {
        from: String,
        divisions: Vec<String>,
    },
    /// an army outside any group with no task, nearest by march and no larger than the need,
    /// holds it whole (its front over the stretch brings it)
    Free { army: String, march_hours: f64 },
    /// the nearest divisions of such an army larger than the need: detached into a new army
    Gather {
        from: String,
        divisions: Vec<String>,
        march_hours: f64,
    },
}

/// March hours from a state to the nearest state of a stretch (the reserve's measure, else the
/// straight march), 0 inside it.
fn hours_to(w: &World, from: StateId, states: &BTreeSet<StateId>) -> Option<f64> {
    if states.contains(&from) {
        return Some(0.0);
    }
    states
        .iter()
        .filter_map(|b| {
            w.reserve_hours(from, *b)
                .or_else(|| super::march::straight_hours(w, &w.march, &w.mover, from, *b))
        })
        .fold(None, |m: Option<f64>, h| Some(m.map_or(h, |m| m.min(h))))
}

/// EVERY STRETCH SPLIT OFF HAS A HOLDER FROM THE FIRST READ ON, WHEREVER ITS DIVISIONS STAND
/// (59 recorded war beds: the holder came only from an army outside any group already standing
/// there; at the first split the stretch's divisions stood in no army or in a group's army, no
/// holder was chosen, nothing was sized or sent, and every run with fewer than four divisions
/// there at the war hour lost 5 to 23 provinces of it). The ladder after [`split`]'s own two
/// steps: the army formed by an earlier order of this ladder; the divisions standing there (of
/// no army: created into one; of a group's army whose plan does not stand: detached into their
/// own); else an army outside any group with no task (`free`) nearest by march: whole when no
/// larger than the need, else its nearest divisions detached into a new army. `may_detach`: a
/// group army may give (its group's plan does not stand). Err names what is missing.
pub fn formation(
    w: &World,
    st: &Stretch,
    forming: &Forming,
    may_detach: impl Fn(&super::world::Army) -> bool,
    free: impl Fn(&super::world::Army) -> bool,
) -> Result<Vec<Formation>, String> {
    // the army formed by an earlier order (the divisions it names, now outside any group)
    let ordered: BTreeSet<&str> = forming
        .iter()
        .filter(|(o, s, _, _)| *o == st.op && !s.is_disjoint(&st.states))
        .flat_map(|(_, _, d, _)| d.iter().map(String::as_str))
        .collect();
    let formed = w
        .armies
        .iter()
        .filter(|a| a.group.is_none())
        .map(|a| {
            (
                a.divs
                    .iter()
                    .filter(|i| ordered.contains(w.divs[**i].id.as_str()))
                    .count(),
                a,
            )
        })
        .filter(|(n, _)| *n > 0)
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.name.cmp(&a.1.name)));
    if let Some((_, a)) = formed {
        return Ok(vec![Formation::Formed(a.name.clone())]);
    }
    let there = |i: &usize| {
        w.divs[*i].state.is_some_and(|s| st.states.contains(&s)) && !w.divs[*i].in_combat
    };
    let mut out = Vec::new();
    // divisions of no army standing there
    let mut loose: BTreeMap<StateId, Vec<String>> = BTreeMap::new();
    for i in w
        .unassigned
        .iter()
        .filter(|i| there(i) && w.divs[**i].army.is_none())
    {
        loose
            .entry(w.divs[*i].state.unwrap_or_default())
            .or_default()
            .push(w.divs[*i].id.clone());
    }
    out.extend(
        loose
            .into_iter()
            .map(|(state, divisions)| Formation::Create { state, divisions }),
    );
    // divisions of a group's army standing there
    let mut held_by_plan: Vec<String> = Vec::new();
    for a in w.armies.iter().filter(|a| a.group.is_some()) {
        let mut ids: Vec<String> = a
            .divs
            .iter()
            .filter(|i| there(i))
            .map(|i| w.divs[*i].id.clone())
            .collect();
        if ids.is_empty() {
            continue;
        }
        if !may_detach(a) {
            held_by_plan.push(format!(
                "{} ({} of {}, its plan stands)",
                a.name,
                ids.len(),
                a.group.as_deref().unwrap_or("")
            ));
            continue;
        }
        ids.sort();
        ids.truncate(a.divs.len().saturating_sub(1));
        if !ids.is_empty() {
            out.push(Formation::Detach {
                from: a.name.clone(),
                divisions: ids,
            });
        }
    }
    if !out.is_empty() {
        return Ok(out);
    }
    // an army outside any group with no task, nearest by march
    let need = st.need.max(1);
    let near = w
        .armies
        .iter()
        .filter(|a| a.group.is_none() && !a.divs.is_empty() && free(a))
        .filter_map(|a| {
            let mut ds: Vec<(f64, &str)> = a
                .divs
                .iter()
                .filter(|i| !w.divs[**i].in_combat)
                .filter_map(|i| {
                    Some((
                        hours_to(w, w.divs[*i].state?, &st.states)?,
                        w.divs[*i].id.as_str(),
                    ))
                })
                .collect();
            ds.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(y.1)));
            let h = ds.first()?.0;
            Some((h, a, ds))
        })
        .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.name.cmp(&y.1.name)));
    match near {
        Some((h, a, _)) if a.divs.len() <= need => Ok(vec![Formation::Free { army: a.name.clone(), march_hours: h }]),
        Some((_, a, ds)) => {
            let take: Vec<(f64, &str)> = ds.into_iter().take(need.min(a.limit as usize).min(a.divs.len() - 1)).collect();
            let h = take.iter().map(|x| x.0).fold(0.0, f64::max);
            Ok(vec![Formation::Gather { from: a.name.clone(), divisions: take.into_iter().map(|x| x.1.to_string()).collect(), march_hours: h }])
        }
        None => Err(format!(
            "no division stands on it outside a group whose plan stands{}; no army outside any group without a task reaches it by march",
            if held_by_plan.is_empty() { String::new() } else { format!(" (there: {})", held_by_plan.join(", ")) }
        )),
    }
}

/// A stretch's cover for the declaration check: its holder, the divisions standing on its states,
/// the holder's divisions read MARCHING there and the hour the last of them arrives, against its
/// need (`need_read` false: the enemy next to it is not read state by state yet, the need is
/// unknown and published as null: an unread value never holds a war).
/// ON THE WAY IS READ BACK, NEVER ASSUMED (a war bed held its declaration 39 days on "24 on the
/// way": the holder stood in a group whose front spread it along the main border, no order sent
/// one division to the stretch, the stretch had no land link to them, and the arrival was a
/// straight-line guess from where they stood): a holder division counts as arriving only when
/// its holder stands outside any group (a grouped holder is moved by its group's front, not
/// toward the stretch) and its read heading lies on the stretch or closer to it by land march
/// than where it stands. The rest are published as `idle` (standing, or moving elsewhere) and
/// `no_land_route` (no land march to the stretch from where they stand).
pub fn cover(w: &World, st: &Stretch, need_read: bool) -> Value {
    let standing = w
        .divs
        .iter()
        .filter(|d| d.state.is_some_and(|s| st.states.contains(&s)))
        .count();
    let holder = st
        .army
        .as_ref()
        .and_then(|a| w.army_index.get(a))
        .map(|i| &w.armies[*i]);
    let grouped = holder.is_some_and(|a| a.group.is_some());
    let land = |s: StateId| -> Option<f64> {
        if st.states.contains(&s) {
            return Some(0.0);
        }
        st.states
            .iter()
            .filter_map(|b| w.reserve_hours(s, *b))
            .fold(None, |m: Option<f64>, h| Some(m.map_or(h, |m| m.min(h))))
    };
    let (mut marching, mut idle, mut no_route) = (Vec::new(), 0usize, 0usize);
    for d in holder
        .into_iter()
        .flat_map(|a| a.divs.iter().map(|i| &w.divs[*i]))
        .filter(|d| !d.state.is_some_and(|s| st.states.contains(&s)))
    {
        let here = d.state.and_then(land);
        let next = d.heading.and_then(|p| w.state_of_prov(p));
        match (here, next.and_then(land)) {
            (Some(h), Some(n)) if !grouped && n < h => marching.push(h),
            _ if !grouped && next.is_some_and(|s| st.states.contains(&s)) => marching.push(
                d.state
                    .and_then(|s| hours_to(w, s, &st.states))
                    .unwrap_or(0.0),
            ),
            (None, _) => no_route += 1,
            _ => idle += 1,
        }
    }
    let last = marching.iter().copied().fold(0.0, f64::max);
    json!({"operation": st.op, "enemies": st.enemies, "states": st.states, "holder": st.army, "need": if need_read { json!(st.need) } else { Value::Null },
        "standing": standing, "arriving": marching.len(), "idle": idle, "no_land_route": no_route, "holder_grouped": grouped,
        "arrives_in_hours": json!(last)})
}

/// The hour the slowest transfer of a sizing arrives (the order's hour plus its march), None
/// when nothing is sent or no march time is known.
pub fn arrives(s: &Sizing, hour: i64) -> Option<i64> {
    s.transfers
        .iter()
        .filter_map(|(_, _, h)| *h)
        .fold(None, |m: Option<f64>, h| Some(m.map_or(h, |m| m.max(h))))
        .map(|h| hour + h.ceil() as i64)
}

/// The hold a cut-off part needs at war by the rule of every border of the operation's enemy (the
/// allocation's [`border_hold_need`](super::alloc) and its cut-off keep): each segment of the
/// stretch against its enemies at war, its frontage need or its war need, whichever is larger.
pub fn hold_need(m: &FrontModel, st: &Stretch) -> usize {
    m.segments
        .iter()
        .filter(|g| {
            g.relation == super::front::Relation::War
                && st.enemies.contains(&g.tag)
                && st.states.contains(&g.own_state)
        })
        .map(|g| g.need.max(g.need_if_war))
        .sum()
}

/// What a cut-off part does with the divisions above its hold this hour.
#[derive(Clone, Debug, PartialEq)]
pub struct PartAttack {
    /// "attack" (the surplus fights from the part), "hold" (no surplus, or the odds or the
    /// supply say no: the surplus stays in the part, named)
    pub chosen: &'static str,
    /// the hold need (never lowered by the attack)
    pub hold: usize,
    /// the holder's divisions detached this hour to the part's attacking army (empty: none)
    pub detach: Vec<String>,
    /// the part's attacking army as read (None: none yet; a detach without `into` forms it)
    pub attacker: Option<String>,
    /// the attacker's divisions sent back into the holder this hour (the holder below the hold
    /// need; empty: none)
    pub recall: Vec<String>,
    /// the decision row, with its inputs (UNKNOWN named)
    pub row: Value,
}

/// A PART CUT OFF FROM THE REST IS A SECOND AXIS (war beds: an exclave's 21 divisions kept the
/// land in 3 of 3 wars, but stood there all war against a hold need of 11 to 16 while the main
/// front ran short; surrender progress fell from 0.57-0.86 to 0.41-0.44): the holder keeps the
/// part's hold need ([`hold_need`]) and never attacks with it; every division of the holder
/// above it goes to one attacking army of the part (outside any group, its own front and
/// offensive drawn by the lines as any attacker of the operation), when the attack odds of the
/// part's best segment reach the plan's confidence and the supply read on the part carries an
/// attack (the operation's supply line). Unread odds or supply count against the attack: the
/// surplus is held in the part and the row says why (shipping it out is not built). `attacker`:
/// an army outside any group, not the holder, standing wholly on the part.
#[allow(clippy::too_many_arguments)]
pub fn part_attack(
    w: &World,
    st: &Stretch,
    hold: usize,
    attack_p: Option<f64>,
    confidence: f64,
    min_supply: f64,
    ports: &Ports,
    hour: i64,
) -> Option<PartAttack> {
    let holder = &w.armies[*w.army_index.get(st.army.as_ref()?)?];
    let attacker = w
        .armies
        .iter()
        .filter(|a| a.name != holder.name && a.group.is_none() && !a.divs.is_empty())
        .find(|a| {
            a.divs
                .iter()
                .all(|i| w.divs[*i].state.is_some_and(|s| st.states.contains(&s)))
        })
        .map(|a| a.name.clone());
    let on_part: Vec<&super::world::Div> = w
        .divs
        .iter()
        .filter(|d| d.state.is_some_and(|s| st.states.contains(&s)))
        .collect();
    let read: Vec<f64> = on_part
        .iter()
        .filter(|d| d.supply_read)
        .map(|d| d.supply)
        .collect();
    let supply = (!read.is_empty()).then(|| read.iter().sum::<f64>() / read.len() as f64);
    let port = st.states.iter().map(|s| ports.rank(*s)).max().unwrap_or(0);
    let surplus = holder.divs.len().saturating_sub(hold);
    let (chosen, reason) = match (attack_p, supply) {
        _ if surplus == 0 => ("hold", "the holder has no division above the part's hold need: it holds with all of them"),
        (None, _) => ("hold", "UNKNOWN attack odds on the part's segments: the surplus is held in the part"),
        (Some(p), _) if p < confidence => ("hold", "below the plan's attack confidence on every segment of the part: the surplus is held in the part"),
        (_, None) => ("hold", "UNKNOWN supply on the part (no division's supply read there): the surplus is held in the part (shipping it out is not built)"),
        (_, Some(s)) if s < min_supply => ("hold", "the part's supply is under the operation's supply line: it cannot carry an attack; the surplus is held in the part (shipping it out is not built)"),
        _ => ("attack", "the divisions above the part's hold need attack from it in their own army: the holder keeps the need and never attacks with it"),
    };
    let detach: Vec<String> = if chosen == "attack" {
        // the free ones (not in battle) nearest the enemy first: those on a state of the part
        // with the largest hold need share, then by id
        let mut free: Vec<&super::world::Div> = holder
            .divs
            .iter()
            .map(|i| &w.divs[*i])
            .filter(|d| !d.in_combat)
            .collect();
        free.sort_by(|a, b| {
            let na = a
                .state
                .and_then(|s| st.need_by_state.get(&s))
                .copied()
                .unwrap_or(0);
            let nb = b
                .state
                .and_then(|s| st.need_by_state.get(&s))
                .copied()
                .unwrap_or(0);
            nb.cmp(&na).then(a.id.cmp(&b.id))
        });
        // a detach leaves the donor one division at least, and the hold at its need
        free.into_iter()
            .take(surplus.min(holder.divs.len().saturating_sub(hold.max(1))))
            .map(|d| d.id.clone())
            .collect()
    } else {
        Vec::new()
    };
    // THE HOLD COMES BACK FIRST (a war bed: the part's need read 14, dipped to 7 for a day, the
    // holder gave 8 to the attacker, the need read 14 again with the holder at 7 and the
    // attacker's 20 marched out of the main state; the state fell): with the holder below the
    // hold need against the enemy opposite today, the attacker's divisions standing in the part,
    // not fighting, go back into the holder up to the shortfall (the state with the largest need
    // first). Nothing is detached the same hour.
    let deficit = hold.saturating_sub(holder.divs.len());
    let recall: Vec<String> = match attacker
        .as_ref()
        .and_then(|a| w.army_index.get(a))
        .map(|i| &w.armies[*i])
    {
        Some(att) if deficit > 0 => {
            let mut back: Vec<&super::world::Div> = att
                .divs
                .iter()
                .map(|i| &w.divs[*i])
                .filter(|d| !d.in_combat && d.state.is_some_and(|s| st.states.contains(&s)))
                .collect();
            back.sort_by(|a, b| {
                let na = a
                    .state
                    .and_then(|s| st.need_by_state.get(&s))
                    .copied()
                    .unwrap_or(0);
                let nb = b
                    .state
                    .and_then(|s| st.need_by_state.get(&s))
                    .copied()
                    .unwrap_or(0);
                nb.cmp(&na).then(a.id.cmp(&b.id))
            });
            // the attacker keeps one division (the army stands), the holder's room is the limit
            let room = (holder.limit as usize).saturating_sub(holder.divs.len());
            back.into_iter()
                .take(deficit.min(att.divs.len().saturating_sub(1)).min(room))
                .map(|d| d.id.clone())
                .collect()
        }
        _ => Vec::new(),
    };
    let (chosen, reason) = if recall.is_empty() {
        (chosen, reason)
    } else {
        ("hold", "the holder is below the part's hold need against the enemy opposite: the attacker's divisions standing in the part go back into it first")
    };
    let row = json!({"kind": "part_attack", "operation": st.op, "hour": hour, "states": st.states, "holder": holder.name, "attacker": attacker,
        "holder_divisions": holder.divs.len(), "hold_need": hold, "deficit": deficit, "recall": recall.len(), "stretch_need": st.need, "surplus": surplus, "detach": detach.len(), "chosen": chosen,
        "attack_p": attack_p.map_or(json!("UNKNOWN"), |p| json!(p)), "confidence": confidence,
        "supply": supply.map_or(json!("UNKNOWN"), |s| json!(s)), "min_supply": min_supply, "supply_read_divisions": read.len(), "port_rank": port,
        "reason": reason});
    Some(PartAttack {
        chosen,
        hold,
        detach,
        attacker,
        recall,
        row,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::front::FrontParams;
    use crate::exec_units::odds::GroundRules;
    use crate::exec_units::world::TemplateBook;

    /// THE ENEMY'S RESERVE COUNTS ONCE OVER A STRETCH: two own states cut off from the main
    /// border, each facing an enemy state with a few divisions seen; the enemy reader's worst
    /// case puts its whole reserve on each segment. The stretch's enemy is what is seen plus the
    /// reserve once, and its need is the seen needs plus the largest lift, never the sum of two
    /// whole reserves (a live bed: 81 "next to" a stretch facing about 11, need 92).
    #[test]
    fn the_enemy_reserve_counts_once_over_a_stretch() {
        let mut w = crate::exec_units::synth::two_borders(
            &[(1, 4), (2, 4), (3, 10), (4, 10), (5, 10)],
            &[
                (11, "E", Some(3.0)),
                (12, "E", Some(3.0)),
                (13, "E", Some(3.0)),
                (14, "E", Some(3.0)),
                (15, "E", Some(3.0)),
            ],
            &[(1, 11), (2, 12), (3, 13), (4, 14), (5, 15)],
        );
        let base = FrontModel::build(
            &w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        );
        for k in ["1:E", "2:E", "3:E", "4:E", "5:E"] {
            w.seg_threat.insert(k.into(), (30.0, 30.0, 24));
        }
        let m = FrontModel::build(
            &w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        );
        let mut graph: Graph = Graph::new();
        graph.insert(10, (1, vec![20]));
        graph.insert(20, (2, vec![10]));
        graph.insert(30, (3, vec![40]));
        graph.insert(40, (4, vec![30, 50]));
        graph.insert(50, (5, vec![40]));
        let own: BTreeSet<StateId> = [1, 2, 3, 4, 5].into();
        let st = split(&w, &m, &graph, &own, "op", &["E".to_string()], &Vec::new()).unwrap();
        assert_eq!(st.len(), 1);
        let s = &st[0];
        assert_eq!(s.states, [1, 2].into());
        let seg = |k: &str| &m.segments[m.by_key[k]];
        let one = seg("1:E").need_by_odds_worst;
        let seen: usize = ["1:E", "2:E"]
            .iter()
            .map(|k| seg(k).need_by_odds_seen)
            .sum();
        eprintln!(
            "[reserve] one {one} seen {seen} need {} enemy {}",
            s.need, s.enemy_divisions
        );
        assert!(
            one > seg("1:E").need_by_odds_seen,
            "the worst case lifts a segment's need"
        );
        assert_eq!(
            s.need,
            seen + one - seg("1:E").need_by_odds_seen,
            "seen needs plus one lift"
        );
        assert!(s.need < 2 * one, "never two whole reserves");
        assert!(
            (s.enemy_divisions - 30.0 - 3.0).abs() < 1e-6,
            "{}",
            s.enemy_divisions
        );
        // without the reader the need is the seen need (as before)
        let s0 = &split(
            &w,
            &base,
            &graph,
            &own,
            "op",
            &["E".to_string()],
            &Vec::new(),
        )
        .unwrap()[0];
        assert_eq!(s0.need, seen);
    }

    /// A world of renamed countries (player "XYZ", enemy "QRS"): own states 1..=7; the main
    /// border 3-4-5 linked by land, and two pieces apart from it: {1, 2} and {7}; army "A0" (outside
    /// any group) on the main border, 4 a state; every state's centre read (the straight march).
    fn pieces() -> (World, FrontModel, Graph, BTreeSet<StateId>) {
        let mut w = crate::exec_units::synth::two_borders(
            &[(1, 0), (2, 0), (3, 4), (4, 4), (5, 4), (7, 0)],
            &[
                (11, "QRS", Some(3.0)),
                (12, "QRS", Some(3.0)),
                (13, "QRS", Some(3.0)),
                (14, "QRS", Some(3.0)),
                (15, "QRS", Some(3.0)),
                (17, "QRS", Some(3.0)),
            ],
            &[(1, 11), (2, 12), (3, 13), (4, 14), (5, 15), (7, 17)],
        );
        let old = w.player.clone();
        w.player = Some("XYZ".into());
        for st in w.states.values_mut() {
            if st.controller == old {
                st.controller = Some("XYZ".into());
                st.owner = Some("XYZ".into());
            }
        }
        for s in [1u32, 2, 3, 4, 5, 7] {
            w.state_centre.insert(s, (f64::from(s) * 10.0, 0.0));
        }
        let m = FrontModel::build(
            &w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        );
        let mut graph: Graph = Graph::new();
        graph.insert(10, (1, vec![20]));
        graph.insert(20, (2, vec![10]));
        graph.insert(30, (3, vec![40]));
        graph.insert(40, (4, vec![30, 50]));
        graph.insert(50, (5, vec![40]));
        graph.insert(70, (7, vec![]));
        (w, m, graph, [1, 2, 3, 4, 5, 7].into())
    }

    fn add_div(w: &mut World, id: &str, army: Option<&str>, state: StateId) -> usize {
        let i = w.divs.len();
        w.divs.push(crate::exec_units::world::Div {
            id: id.into(),
            army: army.map(str::to_string),
            state: Some(state),
            province: Some(state * 100),
            read: true,
            ..Default::default()
        });
        w.div_index.insert(id.into(), i);
        if let Some(a) = army.and_then(|a| w.army_index.get(a).copied()) {
            w.armies[a].divs.push(i);
            *w.armies[a].states.entry(state).or_default() += 1;
        } else {
            w.unassigned.insert(i);
        }
        i
    }

    /// EVERY STRETCH HAS A HOLDER FROM THE FIRST READ ON, WHEREVER ITS DIVISIONS STAND (59 recorded
    /// war beds: with no army outside a group standing there no holder was chosen, nothing was
    /// sized, and the land was lost), for renamed countries and for two separate pieces apart
    /// from the main border: divisions of no army there are created into an army there; divisions
    /// of a group's army there are detached into their own (the donor keeps one), never from a
    /// group whose plan stands; with none there, an army outside any group with no task nearest
    /// by march holds whole when no larger than the need, else its nearest divisions are
    /// gathered into a new one; the army formed is the holder on the next read; with nothing at
    /// all the answer names what is missing.
    #[test]
    fn every_stretch_gets_a_holder_wherever_its_divisions_stand() {
        let (w0, m, graph, own) = pieces();
        let qrs = ["QRS".to_string()];
        let st = split(&w0, &m, &graph, &own, "op", &qrs, &Vec::new()).unwrap();
        assert_eq!(
            st.iter().map(|s| s.states.clone()).collect::<Vec<_>>(),
            vec![BTreeSet::from([1, 2]), BTreeSet::from([7])],
            "two pieces apart"
        );
        assert!(st.iter().all(|s| s.army.is_none() && s.need > 0), "{st:?}");
        let any = |_: &crate::exec_units::world::Army| true;
        // divisions of no army standing on each piece: an army is created of them where they stand
        let mut w = w0.clone();
        add_div(&mut w, "u1", None, 1);
        add_div(&mut w, "u2", None, 2);
        add_div(&mut w, "u7", None, 7);
        let f: Vec<Vec<Formation>> = st
            .iter()
            .map(|s| formation(&w, s, &Vec::new(), any, any).unwrap())
            .collect();
        assert_eq!(
            f[0],
            vec![
                Formation::Create {
                    state: 1,
                    divisions: vec!["u1".into()]
                },
                Formation::Create {
                    state: 2,
                    divisions: vec!["u2".into()]
                }
            ]
        );
        assert_eq!(
            f[1],
            vec![Formation::Create {
                state: 7,
                divisions: vec!["u7".into()]
            }]
        );
        // the next read: the army created holds them, outside any group: it is the holder
        let mut w2 = w0.clone();
        w2.army_index.insert("Army 9".into(), w2.armies.len());
        w2.armies.push(crate::exec_units::world::Army {
            name: "Army 9".into(),
            limit: 24,
            ..Default::default()
        });
        add_div(&mut w2, "u1", Some("Army 9"), 1);
        let forming: Forming = vec![(
            "op".into(),
            [1, 2].into(),
            vec!["u1".into(), "u2".into()],
            0,
        )];
        let again = split(&w2, &m, &graph, &own, "op", &qrs, &Vec::new()).unwrap();
        assert_eq!(
            again[0].army.as_deref(),
            Some("Army 9"),
            "an army outside any group standing there is the holder ([split]'s own step)"
        );
        let mut w3 = w2.clone();
        w3.divs[w3.div_index["u1"]].state = Some(3);
        assert_eq!(
            formation(&w3, &st[0], &forming, any, any).unwrap(),
            vec![Formation::Formed("Army 9".into())],
            "the army formed for it, wherever it stands now"
        );
        // divisions of a group's army standing there: detached into their own, the donor keeps one
        let mut wg = w0.clone();
        wg.armies[0].group = Some("Group 1".into());
        add_div(&mut wg, "g1", Some("A0"), 1);
        add_div(&mut wg, "g2", Some("A0"), 2);
        assert_eq!(
            formation(&wg, &st[0], &Vec::new(), any, any).unwrap(),
            vec![Formation::Detach {
                from: "A0".into(),
                divisions: vec!["g1".into(), "g2".into()]
            }]
        );
        // never from a group whose plan stands: then an army outside any group with no task
        let plan_stands = |a: &crate::exec_units::world::Army| a.group.is_none();
        let err = formation(&wg, &st[0], &Vec::new(), plan_stands, any).unwrap_err();
        assert!(err.contains("A0 (2 of Group 1, its plan stands)"), "{err}");
        wg.army_index.insert("B".into(), wg.armies.len());
        wg.armies.push(crate::exec_units::world::Army {
            name: "B".into(),
            limit: 24,
            ..Default::default()
        });
        for k in 0..2 {
            add_div(&mut wg, &format!("b{k}"), Some("B"), 3);
        }
        match formation(&wg, &st[0], &Vec::new(), plan_stands, any)
            .unwrap()
            .as_slice()
        {
            [Formation::Free { army, march_hours }] => assert!(army == "B" && *march_hours > 0.0),
            other => panic!("{other:?}"),
        }
        // larger than the need: its nearest divisions are gathered into a new army
        let need = st[0].need;
        for k in 2..need + 3 {
            add_div(&mut wg, &format!("b{k}"), Some("B"), 3);
        }
        match formation(&wg, &st[0], &Vec::new(), plan_stands, any)
            .unwrap()
            .as_slice()
        {
            [Formation::Gather {
                from, divisions, ..
            }] => assert!(
                from == "B" && divisions.len() == need,
                "{divisions:?} need {need}"
            ),
            other => panic!("{other:?}"),
        }
        // an army with a task is not free: what is missing is named
        let no_task = |a: &crate::exec_units::world::Army| a.name != "B";
        assert!(formation(&wg, &st[0], &Vec::new(), plan_stands, no_task)
            .unwrap_err()
            .contains("no army outside any group without a task reaches it"));
    }

    /// ON THE WAY IS READ BACK (the recorded war bed: holder "Army 2" in a group, 2 of its
    /// divisions on the stretch and the rest standing on the main border; the cover said "24 on
    /// the way" every day for 39 days): a holder division counts as arriving only when its holder
    /// stands outside any group and its read heading lies on the stretch; standing divisions are
    /// idle; a grouped holder's divisions never arrive, whatever their heading.
    #[test]
    fn cover_counts_only_divisions_read_marching_to_the_stretch() {
        let (mut w, m, graph, own) = pieces();
        let qrs = ["QRS".to_string()];
        w.army_index.insert("H".into(), w.armies.len());
        w.armies.push(crate::exec_units::world::Army {
            name: "H".into(),
            limit: 24,
            ..Default::default()
        });
        add_div(&mut w, "on", Some("H"), 1);
        for k in 0..4 {
            add_div(&mut w, &format!("main{k}"), Some("H"), 3);
        }
        let st = split(&w, &m, &graph, &own, "op", &qrs, &Vec::new()).unwrap();
        let mut held = st.iter().find(|s| s.states.contains(&1)).unwrap().clone();
        held.army = Some("H".into());
        // the recorded shape: the rest stand where they are: none on the way
        let c = cover(&w, &held, true);
        assert_eq!(
            (c["standing"].as_u64(), c["arriving"].as_u64()),
            (Some(1), Some(0)),
            "{c}"
        );
        assert_eq!(
            c["idle"].as_u64().unwrap() + c["no_land_route"].as_u64().unwrap(),
            4,
            "{c}"
        );
        // one read heading onto the stretch: one on the way
        let to = w
            .divs
            .iter()
            .find(|d| d.state == Some(1))
            .and_then(|d| d.province)
            .unwrap();
        w.provs.insert(
            to,
            crate::exec_units::world::Prov {
                id: to,
                state: 1,
                ..Default::default()
            },
        );
        assert_eq!(
            w.state_of_prov(to),
            Some(1),
            "the stretch's province is read"
        );
        let i = w.div_index["main0"];
        w.divs[i].heading = Some(to);
        let c = cover(&w, &held, true);
        assert_eq!(c["arriving"].as_u64(), Some(1), "{c}");
        // the holder in a group: its group's front moves it, never toward the stretch
        let h = w.army_index["H"];
        w.armies[h].group = Some("Group 1".into());
        let c = cover(&w, &held, true);
        assert_eq!(
            (c["arriving"].as_u64(), c["holder_grouped"].as_bool()),
            (Some(0), Some(true)),
            "{c}"
        );
        // and a kept holder put in a group is kept no longer: the next read has none, the
        // formation ladder detaches what stands there into its own army
        let kept: Kept = vec![("op".into(), held.states.clone(), "H".into())];
        let again = split(&w, &m, &graph, &own, "op", &qrs, &kept).unwrap();
        let s1 = again.iter().find(|s| s.states.contains(&1)).unwrap();
        assert_eq!((s1.army.as_deref(), s1.kept), (None, false), "{s1:?}");
        let any = |_: &crate::exec_units::world::Army| true;
        assert_eq!(
            formation(&w, s1, &Vec::new(), any, any).unwrap(),
            vec![Formation::Detach {
                from: "H".into(),
                divisions: vec!["on".into()]
            }]
        );
        w.armies[h].group = None;
        let s1 = split(&w, &m, &graph, &own, "op", &qrs, &kept)
            .unwrap()
            .into_iter()
            .find(|s| s.states.contains(&1))
            .unwrap();
        assert_eq!(
            (s1.army.as_deref(), s1.kept),
            (Some("H"), true),
            "outside a group it stays kept"
        );
    }

    /// A cut-off part (states 1 and 2, apart from the main border) at war, its holder H with `n`
    /// divisions there (supply read at `supply`, none read with None), and an attacking army
    /// "AT" of the part with `att` divisions.
    fn part(n: usize, att: usize, supply: Option<f64>) -> (World, FrontModel, Stretch) {
        let (mut w, mut m, graph, own) = pieces();
        for g in m.segments.iter_mut() {
            g.relation = crate::exec_units::front::Relation::War;
        }
        let qrs = ["QRS".to_string()];
        let mut st = split(&w, &m, &graph, &own, "op", &qrs, &Vec::new())
            .unwrap()
            .into_iter()
            .find(|s| s.states.contains(&1))
            .unwrap();
        for name in ["H", "AT"] {
            w.army_index.insert(name.into(), w.armies.len());
            w.armies.push(crate::exec_units::world::Army {
                name: name.into(),
                limit: 24,
                ..Default::default()
            });
        }
        for k in 0..n {
            let i = add_div(
                &mut w,
                &format!("h{k:02}"),
                Some("H"),
                1 + (k % 2) as StateId,
            );
            w.divs[i].supply = supply.unwrap_or(1.0);
            w.divs[i].supply_read = supply.is_some();
        }
        for k in 0..att {
            add_div(&mut w, &format!("a{k:02}"), Some("AT"), 1);
        }
        st.army = Some("H".into());
        (w, m, st)
    }

    /// A PART CUT OFF FROM THE REST IS A SECOND AXIS: the hold need is the border rule's (each
    /// segment's frontage or war need, whichever is larger); the holder's divisions above it are
    /// detached to the part's attacking army (into it when one stands there, else into a new
    /// one), the holder keeps exactly the need, and the row carries the odds, the supply, the
    /// port and the need. Divisions in battle never go.
    #[test]
    fn the_surplus_above_a_parts_hold_need_attacks_from_the_part() {
        let (_, m, st0) = part(0, 0, Some(0.9));
        let hold = hold_need(&m, &st0);
        let by_rule: usize = m
            .segments
            .iter()
            .filter(|g| [1, 2].contains(&g.own_state))
            .map(|g| g.need.max(g.need_if_war))
            .sum();
        assert!(hold > 0 && hold == by_rule, "{hold} vs {by_rule}");
        let n = hold + 5;
        let (w, _, st) = part(n, 0, Some(0.9));
        let pa = part_attack(&w, &st, hold, Some(0.8), 0.65, 0.4, &Ports::default(), 0).unwrap();
        assert_eq!(pa.chosen, "attack", "{}", pa.row);
        assert_eq!(
            pa.detach.len(),
            5,
            "every division above the need, none of the hold: {}",
            pa.row
        );
        assert_eq!(
            pa.attacker, None,
            "no attacking army yet: the detach forms one"
        );
        assert_eq!(pa.row["hold_need"], hold);
        assert!(
            (pa.row["supply"].as_f64().unwrap() - 0.9).abs() < 1e-9,
            "{}",
            pa.row
        );
        // an attacking army standing on the part: the surplus goes into it
        let (w, _, st) = part(n, 3, Some(0.9));
        let pa = part_attack(&w, &st, hold, Some(0.8), 0.65, 0.4, &Ports::default(), 0).unwrap();
        assert_eq!(
            (pa.chosen, pa.attacker.as_deref(), pa.detach.len()),
            ("attack", Some("AT"), 5)
        );
    }

    /// THE HOLD COMES BACK FIRST (a war bed: the holder fell to 7 of a need of 14 after a one-day
    /// dip of the need, the attacker's 20 marched out of the main state and the state fell): the
    /// holder below its need takes the shortfall back from the attacker's divisions standing in
    /// the part and not fighting; nothing is detached; the attacker keeps one division.
    #[test]
    fn a_holder_below_its_need_takes_the_shortfall_back_from_the_parts_attacker() {
        let (_, m, st0) = part(0, 0, Some(1.0));
        let hold = hold_need(&m, &st0);
        assert!(hold >= 2, "{hold}");
        let (mut w, _, st) = part(hold - 2, 6, Some(1.0));
        let h = w.army_index["H"];
        w.armies[h].limit = 24;
        let pa = part_attack(&w, &st, hold, Some(0.99), 0.65, 0.4, &Ports::default(), 0).unwrap();
        assert_eq!(
            (pa.chosen, pa.detach.len(), pa.recall.len()),
            ("hold", 0, 2),
            "{}",
            pa.row
        );
        assert_eq!(
            (pa.row["deficit"].clone(), pa.row["recall"].clone()),
            (json!(2), json!(2)),
            "{}",
            pa.row
        );
        let at = w.army_index["AT"];
        assert!(
            pa.recall
                .iter()
                .all(|d| w.armies[at].divs.iter().any(|i| w.divs[*i].id == *d)),
            "the attacker's own: {:?}",
            pa.recall
        );
        // the attacker's fighting divisions stay; it keeps one division at least
        let ids: Vec<usize> = w.armies[at].divs.clone();
        for i in ids.iter().take(5) {
            w.divs[*i].in_combat = true;
        }
        let pa = part_attack(&w, &st, hold, Some(0.99), 0.65, 0.4, &Ports::default(), 0).unwrap();
        assert_eq!(pa.recall.len(), 1, "{}", pa.row);
        assert!(pa.recall.iter().all(|d| !w.divs[w.div_index[d]].in_combat));
        // at its need: nothing comes back
        let (w, _, st) = part(hold, 6, Some(1.0));
        let pa = part_attack(&w, &st, hold, Some(0.99), 0.65, 0.4, &Ports::default(), 0).unwrap();
        assert!(pa.recall.is_empty(), "{}", pa.row);
    }

    /// THE HOLD STAYS AT NEED UNDER THE ATTACK: at or under the need nothing goes; divisions in
    /// battle stay with the holder and are never replaced by a hold division; the holder keeps
    /// the need however the surplus is cut.
    #[test]
    fn a_parts_hold_stays_at_its_need_under_the_attack() {
        let (_, m, st0) = part(0, 0, Some(1.0));
        let hold = hold_need(&m, &st0);
        for n in [hold.saturating_sub(1), hold] {
            let (w, _, st) = part(n, 0, Some(1.0));
            let pa =
                part_attack(&w, &st, hold, Some(0.99), 0.65, 0.4, &Ports::default(), 0).unwrap();
            assert_eq!((pa.chosen, pa.detach.len()), ("hold", 0), "{}", pa.row);
        }
        let (mut w, _, st) = part(hold + 4, 0, Some(1.0));
        let h = w.army_index["H"];
        let ids: Vec<usize> = w.armies[h].divs.clone();
        for i in ids.iter().take(3) {
            w.divs[*i].in_combat = true;
        }
        let pa = part_attack(&w, &st, hold, Some(0.99), 0.65, 0.4, &Ports::default(), 0).unwrap();
        assert_eq!(pa.chosen, "attack");
        assert!(
            pa.detach.len() <= 4 && w.armies[h].divs.len() - pa.detach.len() >= hold,
            "{}",
            pa.row
        );
        assert!(pa.detach.iter().all(|d| !w.divs[w.div_index[d]].in_combat));
    }

    /// NO ATTACK THE PART'S SUPPLY CANNOT CARRY: supply read under the operation's line, supply
    /// unread (the default value is never taken as read), or the odds unread or under the plan's
    /// confidence: the surplus is held in the part and the row says why.
    #[test]
    fn no_attack_from_a_part_whose_supply_cannot_carry_it() {
        let (_, m, st0) = part(0, 0, Some(1.0));
        let hold = hold_need(&m, &st0);
        for (supply, p, why) in [
            (Some(0.2), Some(0.9), "supply line"),
            (None, Some(0.9), "UNKNOWN supply"),
            (Some(0.9), None, "UNKNOWN attack odds"),
            (Some(0.9), Some(0.5), "confidence"),
        ] {
            let (w, _, st) = part(hold + 6, 0, supply);
            let pa = part_attack(&w, &st, hold, p, 0.65, 0.4, &Ports::default(), 0).unwrap();
            assert_eq!(
                (pa.chosen, pa.detach.len()),
                ("hold", 0),
                "{why}: {}",
                pa.row
            );
            assert!(
                pa.row["reason"].as_str().unwrap().contains(why),
                "{why}: {}",
                pa.row
            );
            assert_eq!(pa.row["surplus"], 6);
        }
    }
}
