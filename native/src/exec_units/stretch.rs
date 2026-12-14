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

/// Province rows of a `hoi4_province_graph` answer into the kept graph.
pub fn keep(graph: &mut Graph, body: &Value) {
    for p in body["provinces"].as_array().into_iter().flatten() {
        let (Some(id), Some(s)) = (p["province"].as_u64(), p["state_id"].as_u64()) else { continue };
        let n: Vec<u32> = p["neighbours"].as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|v| v as u32)).collect();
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
    pub enemy_divisions: f64,
    /// the army that holds it (most divisions on it, outside any group), when one stands there
    pub army: Option<String>,
    pub why: String,
}

/// The state links of our own states through the province graph.
fn links(w: &World, graph: &Graph) -> BTreeMap<StateId, BTreeSet<StateId>> {
    let other = |s: StateId| w.controller(s).is_some_and(|c| Some(c) != w.player.as_deref());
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
pub fn split(w: &World, m: &FrontModel, graph: &Graph, own_read: &BTreeSet<StateId>, op: &str, enemies: &[String]) -> Result<Vec<Stretch>, String> {
    let border: BTreeSet<StateId> = m.segments.iter().filter(|s| enemies.contains(&s.tag)).map(|s| s.own_state).collect();
    if border.is_empty() {
        return Ok(Vec::new());
    }
    let graphed: BTreeSet<StateId> = graph.values().map(|(s, _)| *s).collect();
    if own_read.is_empty() {
        return Err("no own states read yet: the graph's completeness cannot be judged".into());
    }
    let missing: Vec<StateId> = own_read.union(&border).filter(|s| !graphed.contains(s)).copied().collect();
    if !missing.is_empty() {
        return Err(format!("the province graph of our states is incomplete: {} of {} not read", missing.len(), own_read.union(&border).count()));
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
    let divs_on = |part: &BTreeSet<StateId>| -> u32 { w.armies.iter().map(|a| a.states.iter().filter(|(s, _)| part.contains(s)).map(|(_, n)| *n).sum::<u32>()).sum() };
    let main = (0..parts.len())
        .max_by(|a, b| parts[*a].len().cmp(&parts[*b].len()).then(divs_on(&parts[*a]).cmp(&divs_on(&parts[*b]))).then(parts[*b].first().cmp(&parts[*a].first())))
        .unwrap_or(0);
    let mut out = Vec::new();
    for (k, part) in parts.into_iter().enumerate() {
        if k == main {
            continue;
        }
        let segs: Vec<&super::front::Segment> = m.segments.iter().filter(|s| enemies.contains(&s.tag) && part.contains(&s.own_state)).collect();
        let need: usize = segs.iter().map(|s| s.need_if_war).sum();
        let facing: BTreeSet<StateId> = segs.iter().flat_map(|s| s.enemy_states.iter().copied()).collect();
        let enemy_divisions: f64 = facing.iter().filter_map(|s| w.states.get(s).and_then(|x| x.enemy_divs)).fold(0.0, |a, b| a + b);
        // the army standing on it with the most divisions there, outside any group
        let army = w
            .armies
            .iter()
            .filter(|a| a.group.is_none() && !a.divs.is_empty())
            .map(|a| (a.states.iter().filter(|(s, _)| part.contains(s)).map(|(_, n)| *n).sum::<u32>(), a))
            .filter(|(n, _)| *n > 0)
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.name.cmp(&a.1.name)))
            .map(|(_, a)| a.name.clone());
        let why = format!(
            "states {part:?} have no land link through our territory to the rest of the border with {}: kept out of the group's front; held at war by {} (the enemy next to it: {enemy_divisions} divisions; its segments need {need})",
            enemies.join(","),
            army.as_deref().unwrap_or("no army outside a group standing there")
        );
        out.push(Stretch { op: op.to_string(), enemies: enemies.to_vec(), states: part, need, enemy_divisions, army, why });
    }
    Ok(out)
}

/// The row of a stretch split off (or of a split that could not be judged).
pub fn row(s: &Stretch, hour: i64, held_divisions: u32) -> Value {
    json!({"kind": "stretch_split", "operation": s.op, "hour": hour, "states": s.states, "army": s.army, "need": s.need,
        "army_divisions_there": held_divisions, "short": (s.need as i64 - held_divisions as i64).max(0),
        "enemy_divisions": s.enemy_divisions, "reason": s.why})
}
