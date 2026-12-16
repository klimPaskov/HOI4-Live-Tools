//! How long a reserve needs to reach an own state: the march time the front model compares with
//! the enemy estimate's horizon (worst case counts where the reserve arrives too late).
//!
//! Computed over own (and the target) states as a cheapest-time path (Dijkstra):
//! - distance: between state centres (`hoi4_states` rows x, z in map pixels) times the map's scale;
//! - speed: the reserve's slowest division (template facts `speed` when known, else foot or
//!   motorised march by the template's kind);
//! - infrastructure: the game's speed penalty per missing level (define
//!   INFRASTRUCTURE_MOVEMENT_SPEED_IMPACT, -0.05 per level below the maximum);
//! - terrain: the mean `movement_cost` of the state's provinces (province graph rows);
//! - strategic redeployment where the game offers it (the rail capability): the faster of a march
//!   and a redeployment at its own speed, terrain ignored.
//!
//! Every constant is a game fact or the map's scale, overridable under plan `units.march`. Where a
//! read is missing the step falls back to `fallback_hours` per state, and the fallback is named in
//! the world's `unread` (never silent).

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use serde_json::Value;

use super::world::{StateId, World};

#[derive(Clone, Debug, PartialEq)]
pub struct MarchParams {
    /// km per map pixel: the vanilla map is 5632 pixels around the world (40075 km / 5632)
    pub km_per_pixel: f64,
    /// march speeds by kind when the template's own speed is unknown [km/h]: infantry equipment
    /// 4, motorised and armour about 12 (vanilla equipment maximum_speed)
    pub foot_kmh: f64,
    pub fast_kmh: f64,
    /// the game's speed impact per infrastructure level below the maximum
    pub infra_impact: f64,
    pub infra_max: f64,
    /// strategic redeployment speed [km/h] (vanilla define STRATEGIC_SPEED_BASE)
    pub strategic_kmh: f64,
    /// one state's crossing when its centre or a neighbour's is unread [hours]: about three
    /// provinces of some 50 km at foot speed (the recorded fallback, never the rule)
    pub fallback_hours: f64,
}

impl Default for MarchParams {
    fn default() -> Self {
        MarchParams {
            km_per_pixel: 40075.0 / 5632.0,
            foot_kmh: 4.0,
            fast_kmh: 12.0,
            infra_impact: -0.05,
            infra_max: 5.0,
            strategic_kmh: 10.0,
            fallback_hours: 36.0,
        }
    }
}

impl MarchParams {
    pub fn from_plan(plan: &Value) -> MarchParams {
        let mut p = MarchParams::default();
        let r = &plan["units"]["march"];
        let f = |k: &str, d: f64| {
            r[k].as_f64()
                .filter(|x| x.is_finite() && *x > 0.0)
                .unwrap_or(d)
        };
        p.km_per_pixel = f("km_per_pixel", p.km_per_pixel);
        p.foot_kmh = f("foot_kmh", p.foot_kmh);
        p.fast_kmh = f("fast_kmh", p.fast_kmh);
        p.infra_max = f("infra_max", p.infra_max);
        p.strategic_kmh = f("strategic_kmh", p.strategic_kmh);
        p.fallback_hours = f("fallback_hours", p.fallback_hours);
        if let Some(x) = r["infra_impact"]
            .as_f64()
            .filter(|x| x.is_finite() && *x <= 0.0)
        {
            p.infra_impact = x;
        }
        p
    }
}

/// What the march needs to know of the reserve.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mover {
    /// the slowest division's speed [km/h], when known
    pub kmh: Option<f64>,
    /// every division of the reserve is fast (motorised, mechanised, armour)
    pub fast: bool,
    /// strategic redeployment is offered (the rail capability is proven)
    pub rail: bool,
}

#[derive(PartialEq)]
struct Node(f64, StateId);
impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Node {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.partial_cmp(&self.0)
            .unwrap_or(Ordering::Equal)
            .then(o.1.cmp(&self.1))
    }
}

/// Hours of one step from state `a` into state `b`.
fn step(w: &World, p: &MarchParams, m: &Mover, a: StateId, b: StateId) -> f64 {
    let (Some(ca), Some(cb)) = (w.state_centre.get(&a), w.state_centre.get(&b)) else {
        return p.fallback_hours;
    };
    let km = ((ca.0 - cb.0).powi(2) + (ca.1 - cb.1).powi(2)).sqrt() * p.km_per_pixel;
    let base = m
        .kmh
        .unwrap_or(if m.fast { p.fast_kmh } else { p.foot_kmh });
    let infra = |s: StateId| w.state_infra.get(&s).copied();
    let missing = match (infra(a), infra(b)) {
        (Some(x), Some(y)) => (p.infra_max - (x + y) / 2.0).max(0.0),
        (Some(x), None) | (None, Some(x)) => (p.infra_max - x).max(0.0),
        (None, None) => 0.0,
    };
    let speed = (base * (1.0 + p.infra_impact * missing)).max(base * 0.1);
    let terrain = movement_cost(w, b).unwrap_or(1.0).max(0.1);
    let march = km * terrain / speed;
    if m.rail {
        march.min(km / p.strategic_kmh)
    } else {
        march
    }
}

/// The mean movement cost of a state's provinces, when the province graph read them.
pub fn movement_cost(w: &World, s: StateId) -> Option<f64> {
    let v: Vec<f64> = w
        .state_provs
        .get(&s)
        .into_iter()
        .flatten()
        .filter_map(|p| w.provs.get(p)?.movement_cost)
        .collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Hours for the reserve at `from` to reach `to` over own states (None: no own route).
pub fn hours(w: &World, p: &MarchParams, m: &Mover, from: StateId, to: StateId) -> Option<f64> {
    if from == to {
        return Some(0.0);
    }
    let mut best: HashMap<StateId, f64> = HashMap::from([(from, 0.0)]);
    let mut heap = BinaryHeap::from([Node(0.0, from)]);
    while let Some(Node(t, s)) = heap.pop() {
        if s == to {
            return Some(t);
        }
        if best.get(&s).is_some_and(|b| *b < t) {
            continue;
        }
        for n in w.adj.get(&s).into_iter().flatten() {
            if *n != to && !w.is_own(*n) {
                continue;
            }
            let nt = t + step(w, p, m, s, *n);
            if best.get(n).is_none_or(|b| nt < *b) {
                best.insert(*n, nt);
                heap.push(Node(nt, *n));
            }
        }
    }
    None
}

/// Hours for the reserve at `from` to reach `to` in a straight line between the state centres at
/// its march speed (strategic redeployment where offered): the estimate when the reads hold no
/// own route between them (the province graph is read only for front states). None: a centre unread.
pub fn straight_hours(
    w: &World,
    p: &MarchParams,
    m: &Mover,
    from: StateId,
    to: StateId,
) -> Option<f64> {
    let (a, b) = (w.state_centre.get(&from)?, w.state_centre.get(&to)?);
    let km = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * p.km_per_pixel;
    let march = km
        / m.kmh
            .unwrap_or(if m.fast { p.fast_kmh } else { p.foot_kmh });
    Some(if m.rail {
        march.min(km / p.strategic_kmh)
    } else {
        march
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        let mut w = crate::exec_units::synth::two_borders(
            &[(1, 2), (2, 2), (3, 2)],
            &[(11, "E", Some(4.0))],
            &[(1, 11)],
        );
        for (a, b) in [(1, 2), (2, 3)] {
            w.adj.entry(a).or_default().insert(b);
            w.adj.entry(b).or_default().insert(a);
        }
        w
    }

    #[test]
    fn unread_centres_fall_back_and_read_ones_compute() {
        let mut w = world();
        let p = MarchParams::default();
        let foot = Mover::default();
        assert_eq!(hours(&w, &p, &foot, 3, 1), Some(2.0 * p.fallback_hours));
        // centres 20 pixels apart (about 142 km): at 4 km/h about 36 h per step on full infrastructure
        for (s, x) in [(1, 0.0), (2, 20.0), (3, 40.0)] {
            w.state_centre.insert(s, (x, 0.0));
            w.state_infra.insert(s, 5.0);
        }
        let t = hours(&w, &p, &foot, 3, 1).unwrap();
        assert!((t - 2.0 * 20.0 * p.km_per_pixel / 4.0).abs() < 1e-6, "{t}");
        // fast divisions three times quicker; poor roads slow them; strategic redeployment helps foot
        let fast = hours(
            &w,
            &p,
            &Mover {
                fast: true,
                ..Default::default()
            },
            3,
            1,
        )
        .unwrap();
        assert!((fast * 3.0 - t).abs() < 1e-6);
        for s in [1, 2, 3] {
            w.state_infra.insert(s, 1.0);
        }
        assert!(hours(&w, &p, &foot, 3, 1).unwrap() > t);
        let rail = hours(
            &w,
            &p,
            &Mover {
                rail: true,
                ..Default::default()
            },
            3,
            1,
        )
        .unwrap();
        assert!(rail < t);
    }
}
