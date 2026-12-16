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
        let seen_need = |s: &&super::front::Segment| s.need_by_odds_seen.min(s.need_by_odds);
        let lift = segs.iter().max_by_key(|s| {
            (
                s.need_by_odds - seen_need(s),
                std::cmp::Reverse(s.key.clone()),
            )
        });
        let need: usize = segs.iter().map(seen_need).sum::<usize>()
            + lift.map_or(0, |s| s.need_by_odds - seen_need(s));
        let frontage_need: usize = segs.iter().map(|s| s.need_if_war).sum();
        let mut need_by_state: BTreeMap<StateId, usize> = BTreeMap::new();
        for g in &segs {
            *need_by_state.entry(g.own_state).or_default() += seen_need(g);
        }
        if let Some(l) = lift {
            *need_by_state.entry(l.own_state).or_default() += l.need_by_odds - seen_need(l);
        }
        // the enemy's divisions next to it as the model reads them (its share of each state
        // across), the expectation beyond the seen once
        let seen_of = |s: &&super::front::Segment| s.enemy_seen.unwrap_or(0.0);
        let enemy_divisions: f64 = segs.iter().map(seen_of).sum::<f64>()
            + segs
                .iter()
                .map(|s| (s.enemy.unwrap_or(0.0) - seen_of(s)).max(0.0))
                .fold(0.0, f64::max);
        // the holder kept from an earlier read (its army still there with divisions), else the
        // army standing on it with the most divisions there, outside any group
        let held = kept
            .iter()
            .filter(|(o, states, a)| {
                o == op
                    && !states.is_disjoint(&part)
                    && w.army_index
                        .get(a)
                        .is_some_and(|i| !w.armies[*i].divs.is_empty())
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
        let one = seg("1:E").need_by_odds;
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
}
