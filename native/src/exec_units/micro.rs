//! DIVISION ORDERS BESIDE THE PLANS (micro): where a player gives single divisions direct orders
//! in a war, this owner gives them, once a game day, from the same picture every other layer
//! reads (enemy divisions per province, the province graph and its distances, terrain, supply,
//! our battles and how they go):
//!
//! - breakthrough: an enemy province read empty beside our land (or one where our attack wins)
//!   is a gap; the nearest idle fast divisions drive through it to the junction behind the
//!   enemy's front stacks (the empty enemy province beside the most enemy divisions that stand on
//!   our line, by value per march hour: the map graph's ring around them), and the nearest idle
//!   line division follows into the gap to hold its shoulder (`flank`);
//! - reduce: a closed pocket (enemy provinces, every one read, every outside neighbour ours) is
//!   attacked in its weakest province by every idle division beside it, when the odds pay;
//! - rescue: a division about to be cut off (one own neighbour left, enemy stacks on the others)
//!   steps back one province through that neck; one in a losing battle under the withdraw
//!   organisation steps back to its safest own neighbour and a fresh division takes its place
//!   (`relieve`);
//! - plug: an own province beside an enemy stack with no division in it, on no army's plan line,
//!   gets the nearest reserve division that arrives before the enemy can walk in.
//!
//! AT A PRIORITY THAT NEVER DELAYS A PLAN ORDER: micro takes only divisions no other source took
//! this hour (the arbiter's intents), never one marching or fighting for its army, never a
//! border hold; its orders carry [`MICRO_VALUE`], under every plan order's value, and name
//! divisions only (a plan order names its army or group: the core never defers one for these).
//! Every order has an expiry (its march plus a game day); then the division goes back to its
//! army's plan order. The effect is read the next pictures: arrived, fighting there, or none;
//! an order with no effect is never given again unchanged (the division, kind and target are
//! spent). An input that could not be read is UNKNOWN: it is named in the row and the order
//! that needs it is not given.
//!
//! Pure; the lane offers the intents into its arbiter and publishes the rows. Nothing names a
//! country, a state, a province or a date; distances, speeds and thresholds come from the
//! province graph, the march model (game defines) and the control parameters.
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

use super::alloc::{Allocation, Task};
use super::control::{ControlParams, Intent, OpIntents};
use super::core_draft::{GameHour, DAY};
use super::world::{ProvId, World};

/// The cause prefix of every micro order (the control layer gives these orders [`MICRO_VALUE`]).
pub const CAUSE: &str = "micro:";
/// The value of a micro order: under every plan order's (army plan 4.0, front 3.0, reserve
/// placement 1.0), so where an object is contested the plan order goes first.
pub const MICRO_VALUE: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Breakthrough,
    Flank,
    Reduce,
    Rescue,
    Relieve,
    Plug,
    Reserve,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Breakthrough => "breakthrough",
            Kind::Flank => "flank",
            Kind::Reduce => "reduce",
            Kind::Rescue => "rescue",
            Kind::Relieve => "relieve",
            Kind::Plug => "plug",
            Kind::Reserve => "reserve",
        }
    }
    fn intent(self, to: ProvId) -> Intent {
        match self {
            Kind::Breakthrough | Kind::Reduce => Intent::Exploit { to },
            Kind::Rescue => Intent::Withdraw { to },
            Kind::Flank | Kind::Relieve | Kind::Plug => Intent::Man { at: to },
            Kind::Reserve => Intent::Reserve { at: to },
        }
    }
}

/// One direct order in force.
#[derive(Clone, Debug, PartialEq)]
pub struct Active {
    pub kind: Kind,
    pub to: ProvId,
    pub from: Option<ProvId>,
    pub sent: GameHour,
    pub expires: GameHour,
    pub org0: f64,
    pub cause: String,
}

/// This server life's memory of the owner.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    pub active: BTreeMap<String, Active>,
    /// (division, kind, target) answered without effect: never ordered again unchanged
    pub spent: BTreeSet<(String, Kind, ProvId)>,
    /// the game day decided last
    pub day: Option<GameHour>,
    /// closed pockets seen (key -> provinces), to count the reduced ones
    pub pockets: BTreeMap<String, BTreeSet<ProvId>>,
    /// the day's tally for the day row: orders by kind, effects by kind and result, pockets
    pub orders: BTreeMap<&'static str, u32>,
    pub effects: BTreeMap<String, u32>,
    pub closed: u32,
    pub reduced: u32,
    pub declined: BTreeMap<String, u32>,
    /// the mobile reserve: fast divisions of the main effort held out of the line for the drives
    /// (published: the lane claims them, the allocation's rejoin and the group's stall answers
    /// leave them), sized each day by the gaps the picture expects
    pub reserve: BTreeSet<String>,
}

/// The hour's result.
#[derive(Clone, Debug, Default)]
pub struct Decision {
    pub intents: OpIntents,
    pub rows: Vec<Value>,
}

/// The province picture micro decides on.
struct View<'a> {
    w: &'a World,
    /// own divisions standing per province
    ours: HashMap<ProvId, Vec<usize>>,
    /// provinces an own division marches to
    heading: BTreeSet<ProvId>,
    /// provinces on an army's plan line (the game's front keeps them manned)
    lines: BTreeSet<ProvId>,
}

impl View<'_> {
    fn enemy(&self, p: ProvId) -> Option<f64> {
        self.w.enemy_at.as_ref().and_then(|m| m.get(&p).copied())
    }
    fn enemy_land(&self, p: ProvId) -> bool {
        !self.ours.contains_key(&p)
            && self
                .w
                .state_of_prov(p)
                .and_then(|s| self.w.states.get(&s))
                .and_then(|s| s.controller.as_ref())
                .is_some_and(|c| self.w.enemies.contains(c))
    }
    /// ours: an own division stands there, or its state is ours and no enemy division is read in it
    fn held(&self, p: ProvId) -> bool {
        self.ours.contains_key(&p)
            || (self.w.state_of_prov(p).is_some_and(|s| self.w.is_own(s))
                && self.enemy(p).is_none_or(|n| n <= 0.0))
    }
    fn nbs(&self, p: ProvId) -> Vec<(ProvId, f64)> {
        self.w
            .provs
            .get(&p)
            .map(|x| x.neighbours.clone())
            .unwrap_or_default()
    }
}

#[derive(PartialEq)]
struct Q(f64, ProvId);
impl Eq for Q {}
impl PartialOrd for Q {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Q {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}

/// Hours of a march over one province edge of `dist` map pixels (the graph's distance; an
/// unread distance is a third of a state's fallback crossing, the march model's own estimate).
fn edge_hours(cp: &ControlParams, dist: f64, fast: bool) -> f64 {
    let kmh = if fast {
        cp.march.fast_kmh
    } else {
        cp.march.foot_kmh
    };
    if dist > 0.0 && kmh > 0.0 {
        dist * cp.march.km_per_pixel / kmh
    } else {
        cp.march.fallback_hours / 3.0
    }
}

/// Shortest march hours from `start` to every province `pass` lets through, up to `max` hours.
fn reach(
    v: &View,
    cp: &ControlParams,
    start: ProvId,
    fast: bool,
    max: f64,
    pass: &dyn Fn(ProvId) -> bool,
) -> BTreeMap<ProvId, f64> {
    let mut best: BTreeMap<ProvId, f64> = BTreeMap::new();
    let mut q = BinaryHeap::new();
    best.insert(start, 0.0);
    q.push(Q(0.0, start));
    while let Some(Q(h, p)) = q.pop() {
        if best.get(&p).is_some_and(|b| *b < h) {
            continue;
        }
        for (n, d) in v.nbs(p) {
            let nh = h + edge_hours(cp, d, fast);
            if nh > max || !pass(n) || best.get(&n).is_some_and(|b| *b <= nh) {
                continue;
            }
            best.insert(n, nh);
            q.push(Q(nh, n));
        }
    }
    best
}

/// Whether a division may take a direct order: no other source took it this hour, it does not
/// fight, it does not march (unless `moving_ok`: a drive or a pocket's reduction takes it off its
/// army's march), it is fit and supplied, not a border hold, and no order of ours is in force.
fn free(
    w: &World,
    i: usize,
    a: &Allocation,
    taken: &OpIntents,
    mem: &Memory,
    cp: &ControlParams,
    moving_ok: bool,
) -> bool {
    let d = &w.divs[i];
    d.read
        && d.army.is_some()
        && !d.in_combat
        && (moving_ok || d.heading.is_none())
        && d.org >= cp.resume_org
        && d.supply >= cp.stop_supply
        && !taken.contains_key(&d.id)
        && !mem.active.contains_key(&d.id)
        && !matches!(a.task.get(&d.id), Some(Task::Hold(_)))
}

/// The free divisions able to reach `to` within `max` hours over our land (plus `to` itself),
/// nearest first: (division index, march hours).
#[allow(clippy::too_many_arguments)]
fn nearest(
    v: &View,
    a: &Allocation,
    taken: &OpIntents,
    mem: &Memory,
    cp: &ControlParams,
    to: ProvId,
    max: f64,
    moving_ok: bool,
    want: &dyn Fn(usize) -> bool,
) -> Vec<(usize, f64)> {
    // a march reversed is the same length: the distances from the target over our land
    let foot = reach(v, cp, to, false, max, &|p| v.held(p));
    let fast = reach(v, cp, to, true, max, &|p| v.held(p));
    let mut out: Vec<(usize, f64)> = Vec::new();
    for (p, idx) in &v.ours {
        for &i in idx {
            let d = &v.w.divs[i];
            let h = if d.fast { fast.get(p) } else { foot.get(p) };
            if let Some(h) = h {
                if *p != to && free(v.w, i, a, taken, mem, cp, moving_ok) && want(i) {
                    out.push((i, *h));
                }
            }
        }
    }
    out.sort_by(|x, y| {
        x.1.total_cmp(&y.1)
            .then(v.w.divs[x.0].id.cmp(&v.w.divs[y.0].id))
    });
    out
}

/// The hours an enemy division needs to walk from the nearest enemy stack into `p` (how long a
/// hole or a gap stays open), with the day the owner decides in.
fn window(v: &View, cp: &ControlParams, p: ProvId) -> f64 {
    v.nbs(p)
        .into_iter()
        .filter(|(n, _)| v.enemy(*n).is_some_and(|e| e > 0.0))
        .map(|(_, d)| edge_hours(cp, d, false))
        .fold(None, |m: Option<f64>, h| Some(m.map_or(h, |x| x.min(h))))
        .unwrap_or(cp.march.fallback_hours)
        + DAY as f64
}

fn fight(w: &World, i: usize) -> f64 {
    let d = &w.divs[i];
    d.org.clamp(0.0, 1.5) * d.strength.clamp(0.0, 1.0)
}

/// The province's attack factor for us: its terrain modifier (game files) when read.
fn ground(w: &World, p: ProvId) -> f64 {
    w.provs
        .get(&p)
        .and_then(|x| x.attack_mod)
        .map(|m| (1.0 + m).max(0.1))
        .unwrap_or(1.0)
}

#[allow(clippy::too_many_arguments)]
fn give(
    out: &mut Decision,
    mem: &mut Memory,
    w: &World,
    i: usize,
    kind: Kind,
    to: ProvId,
    why: String,
    inputs: Value,
    hours: f64,
    hour: GameHour,
) {
    let d = &w.divs[i];
    let cause = format!("{CAUSE}{}:{}->{to}", kind.name(), d.province.unwrap_or(0));
    let expires = hour + hours.ceil() as GameHour + DAY;
    out.intents
        .insert(d.id.clone(), (kind.intent(to), cause.clone()));
    out.rows.push(json!({"kind": "micro_order", "hour": hour, "order": kind.name(), "division": d.id, "army": d.army, "from": d.province,
        "to": to, "march_hours": (hours * 10.0).round() / 10.0, "expires": expires, "org": d.org, "strength": d.strength, "supply": d.supply,
        "inputs": inputs, "why": why}));
    *mem.orders.entry(kind.name()).or_default() += 1;
    mem.active.insert(
        d.id.clone(),
        Active {
            kind,
            to,
            from: d.province,
            sent: hour,
            expires,
            org0: d.org,
            cause,
        },
    );
}

fn decline(
    out: &mut Decision,
    mem: &mut Memory,
    hour: GameHour,
    kind: Kind,
    at: ProvId,
    why: &str,
    inputs: Value,
) {
    *mem.declined
        .entry(format!("{}:{why}", kind.name()))
        .or_default() += 1;
    out.rows.push(json!({"kind": "micro_declined", "hour": hour, "order": kind.name(), "at": at, "why": why, "inputs": inputs}));
}

/// The plan order a division returns to: the one of its army covering where it stands, else
/// its army's first.
fn home_order(w: &World, i: usize) -> Option<i64> {
    let d = &w.divs[i];
    let a = &w.armies[*w.army_index.get(d.army.as_deref()?)?];
    let all = a
        .orders
        .iter()
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()));
    let covering = d
        .state
        .and_then(|s| all.clone().find(|o| o.states.contains(&s)).map(|o| o.id));
    covering
        .or_else(|| a.orders.first().map(|o| o.id))
        .filter(|id| *id > 0)
}

/// Review the orders in force: keep those marching, close those arrived, expired or without
/// effect (read back), and send their divisions back to their army's plan.
fn review(
    w: &World,
    cp: &ControlParams,
    taken: &OpIntents,
    mem: &mut Memory,
    out: &mut Decision,
    hour: GameHour,
) {
    let mut done: Vec<(String, &'static str)> = Vec::new();
    for (id, a) in &mem.active {
        let Some(&i) = w.div_index.get(id) else {
            done.push((id.clone(), "gone"));
            continue;
        };
        let d = &w.divs[i];
        let there = d.province == Some(a.to);
        let going = d.heading == Some(a.to);
        let result = if there && a.kind == Kind::Rescue && d.org < cp.resume_org {
            None // recovering where it stepped back: the control's recovery holds it
        } else if there {
            Some("arrived")
        } else if d.in_combat && (going || d.province == a.from) {
            if hour >= a.expires {
                Some("fighting")
            } else {
                None
            }
        } else if !going && hour - a.sent >= cp.settle_hours.max(1) {
            Some("no_effect")
        } else if hour >= a.expires {
            Some("expired")
        } else {
            None
        };
        match result {
            None => {
                // still in force: the division keeps its order (no other source took it)
                if !taken.contains_key(id) {
                    out.intents
                        .insert(id.clone(), (a.kind.intent(a.to), a.cause.clone()));
                }
            }
            Some(r) => done.push((id.clone(), r)),
        }
    }
    for (id, r) in done {
        let a = mem.active.remove(&id).expect("listed");
        *mem.effects
            .entry(format!("{}:{r}", a.kind.name()))
            .or_default() += 1;
        if matches!(r, "no_effect" | "expired") {
            mem.spent.insert((id.clone(), a.kind, a.to));
            if a.kind == Kind::Reserve {
                mem.reserve.remove(&id);
            }
        }
        // a reserve division stays out of the line after its order (its drive, its march there)
        let stays = mem.reserve.contains(&id) && r != "gone";
        let i = w.div_index.get(&id).copied();
        let org = i.map(|i| w.divs[i].org);
        out.rows.push(json!({"kind": "micro_effect", "hour": hour, "order": a.kind.name(), "division": id, "to": a.to, "sent": a.sent,
            "result": r, "org_then": a.org0, "org_now": org,
            "next": if matches!(r, "no_effect" | "expired") { "spent: never ordered again to the same province" } else if stays { "held in the mobile reserve" } else { "back to its army's plan" }}));
        // back to its army's plan: a division off every plan order rejoins the one where it stands
        if let Some(i) = i {
            let d = &w.divs[i];
            if a.kind != Kind::Rescue
                && !stays
                && d.plan_order == Some(0)
                && !taken.contains_key(&id)
            {
                if let Some(o) = home_order(w, i) {
                    out.intents.insert(
                        id.clone(),
                        (
                            Intent::Rejoin { order: o },
                            format!("{CAUSE}return:{}", a.kind.name()),
                        ),
                    );
                }
            }
        }
    }
}

/// THE MOBILE RESERVE (a war bed: 215 drives declined for no fast division in time; every fast
/// division stood on a group plan's line): sized each day by the gaps the picture showed that
/// wanted fast divisions none could bring (each gap: the enemy at its junction over one fast
/// division's fight there), drawn from the idle fast divisions of the main effort's mobile army,
/// stood out of the line at the own province (no enemy beside it) that reaches the most of those
/// gaps in their window, and returned to its army's plan when no gap is expected.
#[allow(clippy::too_many_arguments)]
fn size_reserve(
    v: &View,
    a: &Allocation,
    busy: &mut OpIntents,
    cp: &ControlParams,
    mem: &mut Memory,
    out: &mut Decision,
    want: &[(ProvId, f64)],
    ref_fight: f64,
    fight_unread: bool,
    hour: GameHour,
) {
    let w = v.w;
    let need = want.iter().map(|x| x.1).sum::<f64>().ceil() as usize;
    let mobile: BTreeSet<&String> = cp.mobile.values().collect();
    // where it stands: reached from the most wanted gaps in their window, then the fewest hours
    let mut at: BTreeMap<ProvId, (usize, f64)> = BTreeMap::new();
    let mut horizon: f64 = 0.0;
    for (g, _) in want {
        let win = window(v, cp, *g);
        horizon = horizon.max(win + DAY as f64);
        for (p, h) in reach(v, cp, *g, true, win, &|p| v.held(p)) {
            let quiet = !v
                .nbs(p)
                .iter()
                .any(|(n, _)| v.enemy(*n).is_some_and(|e| e > 0.0) || v.enemy_land(*n));
            if v.held(p) && quiet {
                let e = at.entry(p).or_insert((0, 0.0));
                e.0 += 1;
                e.1 += h;
            }
        }
    }
    let spot = at
        .iter()
        .max_by(|x, y| {
            x.1 .0
                .cmp(&y.1 .0)
                .then(y.1 .1.total_cmp(&x.1 .1))
                .then(y.0.cmp(x.0))
        })
        .map(|x| *x.0);
    let mut recruited: Vec<String> = Vec::new();
    let mut released: Vec<String> = Vec::new();
    if let (Some(spot), true) = (spot, mem.reserve.len() < need) {
        let cands = nearest(v, a, busy, mem, cp, spot, horizon, false, &|i| {
            w.divs[i].fast && w.divs[i].army.as_ref().is_some_and(|x| mobile.contains(x))
        });
        for (i, h) in cands {
            if mem.reserve.len() >= need {
                break;
            }
            let id = w.divs[i].id.clone();
            if mem.reserve.contains(&id) || mem.spent.contains(&(id.clone(), Kind::Reserve, spot)) {
                continue;
            }
            give(
                out,
                mem,
                w,
                i,
                Kind::Reserve,
                spot,
                format!(
                    "the mobile reserve: {need} fast divisions wanted by {} gaps",
                    want.len()
                ),
                json!({"need": need, "gaps": want}),
                h,
                hour,
            );
            busy.insert(id.clone(), (Intent::Reserve { at: spot }, String::new()));
            mem.reserve.insert(id.clone());
            recruited.push(id);
        }
    }
    if mem.reserve.len() > need {
        // no gap expected (or fewer): the extra go back to their army's plan first
        let mut by: Vec<(f64, String)> = mem
            .reserve
            .iter()
            .map(|id| {
                // those not standing at today's spot first
                let h = if spot.is_some()
                    && w.div_index.get(id).and_then(|i| w.divs[*i].province) == spot
                {
                    0.0
                } else {
                    1.0
                };
                (h, id.clone())
            })
            .collect();
        by.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
        for (_, id) in by.into_iter().take(mem.reserve.len() - need) {
            mem.reserve.remove(&id);
            if let Some(&i) = w.div_index.get(&id) {
                if !busy.contains_key(&id)
                    && !mem.active.contains_key(&id)
                    && w.divs[i].plan_order == Some(0)
                {
                    if let Some(o) = home_order(w, i) {
                        out.intents.insert(
                            id.clone(),
                            (
                                Intent::Rejoin { order: o },
                                format!("{CAUSE}return:reserve"),
                            ),
                        );
                        busy.insert(id.clone(), (Intent::Rejoin { order: o }, String::new()));
                    }
                }
            }
            released.push(id);
        }
    }
    if need > 0 || !recruited.is_empty() || !released.is_empty() || !mem.reserve.is_empty() {
        out.rows.push(json!({"kind": "micro_reserve", "hour": hour, "event": "day", "need": need, "wanted_gaps": want, "spot": spot,
            "members": mem.reserve, "recruited": recruited, "released": released, "fast_fight": ref_fight,
            "fast_fight_read": if fight_unread { "UNKNOWN: no fast division of the main effort read, a fresh division's counted" } else { "read" },
            "mobile_armies": mobile}));
    }
}

/// An order the control layer could not send this pass (its reason): closed the same hour with
/// its cause, the division, kind and target spent, so the next decision goes around it (never
/// read back a day later as "no effect", never resent unchanged).
pub fn held(mem: &mut Memory, id: &str, why: &str, hour: GameHour) -> Option<Value> {
    let a = mem.active.get(id)?;
    if a.sent != hour {
        // an order sent before and held now (damped, superseded): the review reads its effect
        return None;
    }
    let a = mem.active.remove(id)?;
    *mem.effects
        .entry(format!("{}:held", a.kind.name()))
        .or_default() += 1;
    mem.spent.insert((id.to_string(), a.kind, a.to));
    Some(
        json!({"kind": "micro_effect", "hour": hour, "order": a.kind.name(), "division": id, "to": a.to, "sent": a.sent,
        "result": "held", "reason": why, "next": "spent: the next decision goes around it"}),
    )
}

/// Enemy land cut from its country's main body: the connected pieces of enemy land with `blocked`
/// counted as ours, each piece's every outside neighbour ours (or blocked), that is not the
/// largest piece of its controller's land (the body its supply runs from: the enemy's supply hubs
/// are not read, so the cut is judged by land connection to it). (provinces, enemy divisions read)
/// An unread province inside counts as land without divisions: what stands there is UNKNOWN and
/// adds nothing to the value.
fn cut_off(v: &View, land: &[ProvId], blocked: &BTreeSet<ProvId>) -> Vec<(BTreeSet<ProvId>, f64)> {
    let at = v.w.enemy_at.as_ref();
    let tag = |p: ProvId| {
        v.w.state_of_prov(p)
            .and_then(|s| v.w.states.get(&s))
            .and_then(|s| s.controller.clone())
            .unwrap_or_default()
    };
    let mut seen: BTreeSet<ProvId> = blocked.clone();
    let mut parts: Vec<(BTreeSet<ProvId>, bool, String)> = Vec::new();
    for &s in land {
        if seen.contains(&s) {
            continue;
        }
        let mut comp: BTreeSet<ProvId> = BTreeSet::new();
        let mut stack = vec![s];
        let mut closed = true;
        while let Some(p) = stack.pop() {
            if !comp.insert(p) {
                continue;
            }
            seen.insert(p);
            for (n, _) in v.nbs(p) {
                if comp.contains(&n) || blocked.contains(&n) {
                    continue;
                }
                if v.enemy_land(n) {
                    stack.push(n);
                } else if !v.held(n) {
                    closed = false; // a way out over land neither side's war holds
                }
            }
        }
        parts.push((comp, closed, tag(s)));
    }
    let mut main: BTreeMap<String, usize> = BTreeMap::new();
    for (k, (c, _, t)) in parts.iter().enumerate() {
        if main.get(t).is_none_or(|m| parts[*m].0.len() < c.len()) {
            main.insert(t.clone(), k);
        }
    }
    let mains: BTreeSet<usize> = main.values().copied().collect();
    parts
        .into_iter()
        .enumerate()
        .filter(|(k, (_, closed, _))| *closed && !mains.contains(k))
        .map(|(_, (c, _, _))| {
            let n: f64 = c
                .iter()
                .filter_map(|p| at.and_then(|m| m.get(p)))
                .filter(|e| **e > 0.0)
                .sum();
            (c, n)
        })
        .filter(|x| x.1 > 0.0)
        .collect()
}

/// The enemy land of the picture (sorted).
fn enemy_land(v: &View) -> Vec<ProvId> {
    let mut e: Vec<ProvId> =
        v.w.provs
            .keys()
            .copied()
            .filter(|p| v.enemy_land(*p))
            .collect();
    e.sort_unstable();
    e
}

/// The closed pockets: connected enemy land with enemy divisions, cut from its country's main
/// body, every outside neighbour ours. (provinces, enemy divisions)
/// Two reads: cut from the main body (unread interior allowed), and a ring whose every province
/// is read (an enemy country of one piece, ringed: no main body elsewhere).
fn pockets(v: &View, land: &[ProvId]) -> Vec<(BTreeSet<ProvId>, f64)> {
    let mut out = cut_off(v, land, &BTreeSet::new());
    for x in ringed_read(v) {
        if !out.iter().any(|y| y.0 == x.0) {
            out.push(x);
        }
    }
    out
}

/// A ring of enemy land, every province read, every outside neighbour ours.
fn ringed_read(v: &View) -> Vec<(BTreeSet<ProvId>, f64)> {
    let Some(at) = v.w.enemy_at.as_ref() else {
        return Vec::new();
    };
    let mut seen: BTreeSet<ProvId> = BTreeSet::new();
    let mut out = Vec::new();
    let mut starts: Vec<ProvId> = at
        .iter()
        .filter(|(_, n)| **n > 0.0)
        .map(|(p, _)| *p)
        .collect();
    starts.sort_unstable();
    for s in starts {
        if seen.contains(&s) || !v.enemy_land(s) {
            continue;
        }
        let mut comp: BTreeSet<ProvId> = BTreeSet::new();
        let mut stack = vec![s];
        let mut closed = true;
        while let Some(p) = stack.pop() {
            if !comp.insert(p) {
                continue;
            }
            seen.insert(p);
            if !at.contains_key(&p) {
                closed = false; // a province of it unread: UNKNOWN counts against "closed"
            }
            for (n, _) in v.nbs(p) {
                if comp.contains(&n) {
                    continue;
                }
                if v.enemy_land(n) {
                    stack.push(n);
                } else if !v.held(n) {
                    closed = false;
                }
            }
            if comp.len() > at.len() {
                closed = false;
                break;
            }
        }
        if closed {
            let n: f64 = comp.iter().filter_map(|p| at.get(p)).sum();
            out.push((comp, n));
        }
    }
    out
}

/// Decide the day's direct division orders. `taken`: the divisions other sources gave intents
/// this hour (the arbiter's), never touched.
pub fn decide(
    w: &World,
    a: &Allocation,
    taken: &OpIntents,
    cp: &ControlParams,
    mem: &mut Memory,
    hour: GameHour,
) -> Decision {
    let mut out = decide_day(w, a, taken, cp, mem, hour);
    hold_reserve(w, taken, mem, &mut out, hour);
    out
}

/// The mobile reserve stays out of the line every hour: a member no other source took and no
/// order of ours moves is held where it stands (no order: the allocation's rejoin and the group's
/// stall answers leave it); one another source took, one in battle or one gone leaves the reserve.
fn hold_reserve(
    w: &World,
    taken: &OpIntents,
    mem: &mut Memory,
    out: &mut Decision,
    hour: GameHour,
) {
    let mut left: Vec<(String, &'static str)> = Vec::new();
    for id in &mem.reserve {
        let why = match w.div_index.get(id).map(|i| &w.divs[*i]) {
            None => Some("gone"),
            Some(_) if taken.contains_key(id) => Some("taken_by_a_plan_order"),
            Some(d) if d.in_combat => Some("in_battle"),
            _ => None,
        };
        match why {
            Some(r) => left.push((id.clone(), r)),
            None => {
                if !out.intents.contains_key(id) && !mem.active.contains_key(id) {
                    out.intents
                        .insert(id.clone(), (Intent::Follow, format!("{CAUSE}reserve:hold")));
                }
            }
        }
    }
    for (id, r) in left {
        mem.reserve.remove(&id);
        out.rows.push(json!({"kind": "micro_reserve", "hour": hour, "event": "left", "division": id, "why": r}));
    }
}

fn decide_day(
    w: &World,
    a: &Allocation,
    taken: &OpIntents,
    cp: &ControlParams,
    mem: &mut Memory,
    hour: GameHour,
) -> Decision {
    let mut out = Decision::default();
    if w.enemies.is_empty() {
        if !mem.active.is_empty() {
            mem.active.clear();
        }
        mem.reserve.clear();
        return out;
    }
    review(w, cp, taken, mem, &mut out, hour);
    let today = hour.div_euclid(DAY);
    if mem.day == Some(today) {
        return out;
    }
    // the day row of the day before (orders, effects read, pockets), then a fresh tally
    if mem.day.is_some() {
        out.rows.push(json!({"kind": "micro_day", "hour": hour, "orders": mem.orders, "effects": mem.effects, "pockets_closed": mem.closed,
            "pockets_reduced": mem.reduced, "rescued": mem.orders.get("rescue").copied().unwrap_or(0) + mem.orders.get("relieve").copied().unwrap_or(0),
            "declined": mem.declined, "in_force": mem.active.len(), "spent": mem.spent.len()}));
    }
    mem.day = Some(today);
    mem.orders.clear();
    mem.effects.clear();
    mem.declined.clear();
    mem.closed = 0;
    mem.reduced = 0;
    let mut ours: HashMap<ProvId, Vec<usize>> = HashMap::new();
    let mut heading = BTreeSet::new();
    for (i, d) in w.divs.iter().enumerate() {
        if let Some(p) = d.province {
            ours.entry(p).or_default().push(i);
        }
        if let Some(h) = d.heading {
            heading.insert(h);
        }
    }
    let lines: BTreeSet<ProvId> = w
        .armies
        .iter()
        .flat_map(|a| {
            a.orders
                .iter()
                .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        })
        .flat_map(|o| o.provinces.iter().copied())
        .collect();
    let v = View {
        w,
        ours,
        heading,
        lines,
    };
    if w.enemy_at.is_none() {
        out.rows.push(json!({"kind": "micro_unread", "hour": hour, "unread": "enemy_divisions_by_province",
            "why": "gaps, holes and pockets are UNKNOWN without the per-province enemy read: only rescues from the battles go"}));
    }
    // the divisions given an order this day (each one order)
    let mut busy: OpIntents = taken.clone();
    for (k, x) in &out.intents {
        busy.insert(k.clone(), x.clone());
    }
    let spent = |mem: &Memory, i: usize, k: Kind, to: ProvId| {
        mem.spent.contains(&(w.divs[i].id.clone(), k, to))
    };

    // ---- (c) rescue: about to be cut off, or breaking in a losing battle
    let losing: HashMap<&str, bool> = w
        .battles
        .iter()
        .flat_map(|b| {
            b.ours
                .divisions
                .iter()
                .map(move |(d, _)| (d.as_str(), b.we_win == Some(false)))
        })
        .collect();
    let mut provs: Vec<ProvId> = v.ours.keys().copied().collect();
    provs.sort_unstable();
    for p in provs {
        let nb = v.nbs(p);
        let own: Vec<ProvId> = nb.iter().map(|x| x.0).filter(|n| v.held(*n)).collect();
        let threat: Vec<(ProvId, f64)> = nb
            .iter()
            .filter_map(|(n, _)| v.enemy(*n).filter(|e| *e > 0.0).map(|e| (*n, e)))
            .collect();
        let foes: f64 = threat.iter().map(|x| x.1).sum();
        let here = v.ours[&p].clone();
        // cut off: one way back left, enemy stacks on two sides or more, more of them than of us
        let cut = own.len() == 1 && threat.len() >= 2 && foes > here.len() as f64;
        for &i in &here {
            let d = &w.divs[i];
            if busy.contains_key(&d.id) || mem.active.contains_key(&d.id) || d.army.is_none() {
                continue;
            }
            let breaking = d.in_combat
                && losing.get(d.id.as_str()).copied().unwrap_or(false)
                && (d.org < cp.withdraw_org || d.strength < cp.withdraw_strength);
            if !(cut || breaking) {
                continue;
            }
            // the safest own neighbour: the fewest enemy divisions beside it
            let back = own
                .iter()
                .copied()
                .filter(|n| !spent(mem, i, Kind::Rescue, *n))
                .min_by(|x, y| {
                    let t = |q: ProvId| {
                        v.nbs(q)
                            .iter()
                            .filter_map(|(n, _)| v.enemy(*n))
                            .sum::<f64>()
                    };
                    t(*x).total_cmp(&t(*y)).then(x.cmp(y))
                });
            let inputs = json!({"own_neighbours": own, "enemy_beside": threat, "enemy_divisions": foes, "ours_here": here.len(),
                "in_combat": d.in_combat, "losing": breaking, "org": d.org, "withdraw_org": cp.withdraw_org});
            let Some(back) = back else {
                decline(
                    &mut out,
                    mem,
                    hour,
                    Kind::Rescue,
                    p,
                    "no_own_neighbour",
                    inputs,
                );
                continue;
            };
            // a breaking defender is replaced by a fresh division when one reaches in time; it
            // steps back only when one does or others still stand there (the province is not left)
            let relief = if breaking && v.held(p) {
                let win = window(&v, cp, p);
                nearest(&v, a, &busy, mem, cp, p, win, false, &|_| true)
                    .into_iter()
                    .find(|(j, _)| !spent(mem, *j, Kind::Relieve, p))
            } else {
                None
            };
            if breaking && !cut && relief.is_none() && here.len() <= 1 {
                decline(
                    &mut out,
                    mem,
                    hour,
                    Kind::Rescue,
                    p,
                    "no_relief_and_last_division",
                    inputs,
                );
                continue;
            }
            let why = if cut {
                "about to be cut off: one way back left, enemy stacks on the other sides"
            } else {
                "breaking in a losing battle"
            };
            give(
                &mut out,
                mem,
                w,
                i,
                Kind::Rescue,
                back,
                why.into(),
                inputs.clone(),
                edge_hours(cp, 0.0, d.fast),
                hour,
            );
            busy.insert(d.id.clone(), (Intent::Withdraw { to: back }, String::new()));
            if let Some((j, h)) = relief {
                give(
                    &mut out,
                    mem,
                    w,
                    j,
                    Kind::Relieve,
                    p,
                    format!("relieves {} in the losing battle", d.id),
                    inputs,
                    h,
                    hour,
                );
                busy.insert(w.divs[j].id.clone(), (Intent::Man { at: p }, String::new()));
            }
        }
    }
    if w.enemy_at.is_none() {
        return out;
    }

    // ---- (b) reduce: closed pockets, attacked in their weakest province
    let land = enemy_land(&v);
    let found = pockets(&v, &land);
    // a pocket that shrinks is the same pocket (it overlaps the one seen): never counted closed twice
    let overlaps = |a: &BTreeSet<ProvId>, b: &BTreeSet<ProvId>| a.iter().any(|p| b.contains(p));
    let gone: Vec<String> = mem
        .pockets
        .iter()
        .filter(|(_, c)| !found.iter().any(|(f, _)| overlaps(f, c)))
        .map(|(k, _)| k.clone())
        .collect();
    for (comp, _) in &found {
        let old: Vec<String> = mem
            .pockets
            .iter()
            .filter(|(_, c)| overlaps(comp, c))
            .map(|(k, _)| k.clone())
            .collect();
        if !old.is_empty() {
            for k in old {
                mem.pockets.remove(&k);
            }
            mem.pockets.insert(
                comp.iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join("-"),
                comp.clone(),
            );
        }
    }
    for k in gone {
        let provs = mem.pockets.remove(&k).unwrap_or_default();
        // reduced: no enemy division read in any of its provinces now (else it moved: not counted)
        if provs.iter().all(|p| v.enemy(*p).is_none_or(|n| n <= 0.0)) {
            mem.reduced += 1;
            out.rows.push(
                json!({"kind": "micro_pocket", "hour": hour, "pocket": k, "event": "reduced"}),
            );
        }
    }
    for (comp, n) in &found {
        let key = comp
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join("-");
        if mem.pockets.insert(key.clone(), comp.clone()).is_none() {
            mem.closed += 1;
            out.rows.push(json!({"kind": "micro_pocket", "hour": hour, "pocket": key, "event": "closed", "enemy_divisions": n, "provinces": comp}));
        }
        // the weakest province: the fewest enemy divisions for the ground
        let Some(weak) = comp.iter().copied().min_by(|x, y| {
            let s = |p: ProvId| v.enemy(p).unwrap_or(0.0) / ground(w, p);
            s(*x).total_cmp(&s(*y)).then(x.cmp(y))
        }) else {
            continue;
        };
        let foes = v.enemy(weak).unwrap_or(0.0);
        // every division beside it out of battle attacks, marching or not (the infantry around a
        // closed pocket reduces it at once); the mobile army's fast divisions go on to the next
        // junction and are not taken
        let mut atk: Vec<usize> = Vec::new();
        for (nb, _) in v.nbs(weak) {
            for &i in v.ours.get(&nb).map(|x| x.as_slice()).unwrap_or(&[]) {
                let drives_on = w.divs[i].fast
                    && cp
                        .mobile
                        .values()
                        .any(|m| w.divs[i].army.as_ref() == Some(m));
                if !drives_on
                    && free(w, i, a, &busy, mem, cp, true)
                    && !spent(mem, i, Kind::Reduce, weak)
                {
                    atk.push(i);
                }
            }
        }
        let power: f64 = atk.iter().map(|i| fight(w, *i)).sum::<f64>() * ground(w, weak);
        let odds = if power + foes > 0.0 {
            power / (power + foes)
        } else {
            0.0
        };
        let inputs = json!({"pocket": key, "weakest": weak, "enemy_there": foes, "attackers": atk.len(), "ground": ground(w, weak), "odds": odds, "stop_odds": cp.stop_odds});
        if atk.is_empty() || odds < cp.stop_odds {
            decline(
                &mut out,
                mem,
                hour,
                Kind::Reduce,
                weak,
                if atk.is_empty() {
                    "no_idle_division_beside"
                } else {
                    "odds_below_line"
                },
                inputs,
            );
            continue;
        }
        for i in atk {
            let h = edge_hours(cp, 0.0, w.divs[i].fast);
            give(
                &mut out,
                mem,
                w,
                i,
                Kind::Reduce,
                weak,
                format!("a closed pocket of {n} divisions: its weakest province"),
                inputs.clone(),
                h,
                hour,
            );
            busy.insert(
                w.divs[i].id.clone(),
                (Intent::Exploit { to: weak }, String::new()),
            );
        }
    }
    let in_pocket: BTreeSet<ProvId> = found.iter().flat_map(|(c, _)| c.iter().copied()).collect();

    // ---- (a) breakthrough: a gap, driven through to the junction behind the enemy's front stacks
    let front_stack = |p: ProvId| -> f64 {
        match v.enemy(p) {
            Some(e) if e > 0.0 && v.nbs(p).iter().any(|(n, _)| v.held(*n)) => e,
            _ => 0.0,
        }
    };
    let mut gaps: Vec<(ProvId, &'static str)> = Vec::new();
    // the gaps that wanted fast divisions none could bring (gap, divisions wanted)
    let mut want: Vec<(ProvId, f64)> = Vec::new();
    // one fast division's fight: the mean of the main effort's fast divisions read (a fresh
    // division's when none is read: named in the reserve row)
    let mobile: BTreeSet<&String> = cp.mobile.values().collect();
    let fights: Vec<f64> = w
        .divs
        .iter()
        .enumerate()
        .filter(|(_, d)| d.fast && d.read && d.army.as_ref().is_some_and(|x| mobile.contains(x)))
        .map(|(i, _)| fight(w, i))
        .collect();
    let ref_fight = if fights.is_empty() {
        1.0
    } else {
        fights.iter().sum::<f64>() / fights.len() as f64
    };
    if let Some(at) = w.enemy_at.as_ref() {
        let mut e: Vec<ProvId> = at
            .iter()
            .filter(|(p, n)| **n <= 0.0 && v.enemy_land(**p) && !in_pocket.contains(p))
            .map(|(p, _)| *p)
            .collect();
        e.sort_unstable();
        gaps.extend(
            e.into_iter()
                .filter(|p| v.nbs(*p).iter().any(|(n, _)| v.held(*n)))
                .map(|p| (p, "empty")),
        );
    }
    for b in &w.battles {
        if let (true, Some(true), Some(p)) = (b.we_attack, b.we_win, b.province) {
            if v.enemy_land(p) && !gaps.iter().any(|g| g.0 == p) {
                gaps.push((p, "won_attack"));
            }
        }
    }
    for (gap, how) in gaps {
        // junctions: enemy land through the gap, read empty, by enemy front divisions beside it
        // (the stacks a drive gets behind) and the victory points it takes, per march hour
        let ring = reach(&v, cp, gap, true, window(&v, cp, gap), &|p| {
            v.enemy_land(p) && v.enemy(p).is_some_and(|e| e <= 0.0)
        });
        let vp = |p: ProvId| -> f64 {
            w.state_of_prov(p)
                .and_then(|s| w.states.get(&s))
                .map(|s| {
                    s.vp_rows
                        .iter()
                        .filter(|r| r.2 == Some(p))
                        .map(|r| r.1)
                        .sum()
                })
                .unwrap_or(0.0)
        };
        // THE VALUE OF A DRIVE IS WHAT IT CUTS OFF (a war bed: 31 drives, one pocket closed): the
        // enemy divisions a junction held would cut from their country's main body (the gap and the
        // junction counted ours), over those already cut with the gap alone
        let cut_by = |blocked: &BTreeSet<ProvId>| -> f64 {
            cut_off(&v, &land, blocked).iter().map(|x| x.1).sum()
        };
        let with_gap: BTreeSet<ProvId> = [gap].into_iter().collect();
        let base = cut_by(&with_gap);
        let best = ring
            .iter()
            .map(|(j, h)| {
                let behind: f64 = v.nbs(*j).iter().map(|(n, _)| front_stack(*n)).sum();
                let mut b = with_gap.clone();
                b.insert(*j);
                let cut = (cut_by(&b) - base).max(0.0);
                (
                    *j,
                    behind,
                    vp(*j),
                    (behind + vp(*j) + cut) / (1.0 + h / DAY as f64),
                    cut,
                )
            })
            .filter(|x| x.1 + x.4 > 0.0)
            .max_by(|x, y| x.3.total_cmp(&y.3).then(y.0.cmp(&x.0)));
        let Some((junction, behind, points, score, cut)) = best else {
            continue; // a gap with no enemy beside it: the plans' own advance takes it
        };
        // the enemy that can strike the drive at the junction, against the fast divisions that reach the gap in time
        let counter: f64 = v
            .nbs(junction)
            .iter()
            .filter_map(|(n, _)| v.enemy(*n))
            .filter(|e| *e > 0.0)
            .sum();
        let win = window(&v, cp, gap);
        // THE MOBILE ARMY'S FAST DIVISIONS DRIVE WHILE THEIR ARMY MARCHES (a war bed: 107 drives declined
        // "no fast division in time", every fast division marching under its army's arrow): a mobile
        // army's fast division out of battle is taken off the march for the drive; another army's
        // only when it stands idle
        let fast: Vec<(usize, f64)> = nearest(&v, a, &busy, mem, cp, gap, win, true, &|i| {
            w.divs[i].fast
                && (w.divs[i].heading.is_none()
                    || w.divs[i].army.as_ref().is_some_and(|x| mobile.contains(x)))
        })
        .into_iter()
        .filter(|(i, _)| !spent(mem, *i, Kind::Breakthrough, junction))
        .collect();
        let mut sent: Vec<(usize, f64)> = Vec::new();
        let mut power = 0.0;
        let fast_n = fast.len();
        for (i, h) in fast {
            if power > 0.0 && power * ground(w, junction) >= counter {
                break;
            }
            power += fight(w, i);
            sent.push((i, h));
        }
        // every fast division in time went and the odds are still short: more force wanted
        let fast_short = sent.len() == fast_n;
        let odds = {
            let p = power * ground(w, junction);
            if p + counter > 0.0 {
                p / (p + counter)
            } else {
                0.0
            }
        };
        let inputs = json!({"gap": gap, "gap_by": how, "junction": junction, "enemy_behind": behind, "victory_points": points, "score": score,
            "cuts_off": cut, "cut_read": "land connection to the enemy's largest piece of land; enemy supply hubs UNKNOWN (not read)",
            "counter": counter, "fast_in_time": sent.len(), "window_hours": win, "odds": odds, "stop_odds": cp.stop_odds, "ground": ground(w, junction)});
        if sent.is_empty() || odds < cp.stop_odds {
            // the force this drive wanted (the enemy at the junction over one fast division's
            // fight there): what the mobile reserve is sized by
            if sent.is_empty() || fast_short {
                want.push((
                    gap,
                    (counter / (ref_fight * ground(w, junction)).max(1e-6))
                        .ceil()
                        .max(1.0),
                ));
            }
            decline(
                &mut out,
                mem,
                hour,
                Kind::Breakthrough,
                gap,
                if sent.is_empty() {
                    "no_fast_division_in_time"
                } else {
                    "odds_below_line"
                },
                inputs,
            );
            continue;
        }
        for (i, h) in &sent {
            give(
                &mut out,
                mem,
                w,
                *i,
                Kind::Breakthrough,
                junction,
                format!("through the gap at {gap} behind {behind} enemy divisions"),
                inputs.clone(),
                *h + ring[&junction],
                hour,
            );
            busy.insert(
                w.divs[*i].id.clone(),
                (Intent::Exploit { to: junction }, String::new()),
            );
        }
        // the infantry follows into the gap and holds its shoulder
        if let Some((j, h)) = nearest(&v, a, &busy, mem, cp, gap, win, false, &|i| !w.divs[i].fast)
            .into_iter()
            .find(|(j, _)| !spent(mem, *j, Kind::Flank, gap))
        {
            give(
                &mut out,
                mem,
                w,
                j,
                Kind::Flank,
                gap,
                format!("holds the gap {gap} behind the drive"),
                inputs,
                h,
                hour,
            );
            busy.insert(
                w.divs[j].id.clone(),
                (Intent::Man { at: gap }, String::new()),
            );
        }
    }

    size_reserve(
        &v,
        a,
        &mut busy,
        cp,
        mem,
        &mut out,
        &want,
        ref_fight,
        fights.is_empty(),
        hour,
    );

    // ---- (d) plug: an empty own province beside an enemy stack, on no plan line
    let mut holes: Vec<(ProvId, f64)> = Vec::new();
    let mut cand: Vec<ProvId> = w
        .provs
        .keys()
        .copied()
        .filter(|p| w.state_of_prov(*p).is_some_and(|s| w.is_own(s)))
        .collect();
    cand.sort_unstable();
    for p in cand {
        if v.ours.contains_key(&p) || v.heading.contains(&p) || v.lines.contains(&p) || !v.held(p) {
            continue;
        }
        let threat: f64 = v
            .nbs(p)
            .iter()
            .filter_map(|(n, _)| v.enemy(*n))
            .filter(|e| *e > 0.0)
            .sum();
        if threat > 0.0 {
            holes.push((p, threat));
        }
    }
    holes.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
    for (p, threat) in holes {
        let win = window(&v, cp, p);
        // the reserve: a division the allocation keeps in reserve, or one on no plan order
        // (never the mobile reserve: it waits for the drives) ... and the army's local reserve: a
        // division of the line standing out of contact (no enemy land beside it: the depth of
        // its army's line), never a foot of the front itself (a war bed: 149 holes declined)
        let quiet = |i: usize| {
            w.divs[i]
                .province
                .is_some_and(|q| !v.nbs(q).iter().any(|(n, _)| v.enemy_land(*n)))
        };
        let reserve = |i: usize| {
            !mem.reserve.contains(&w.divs[i].id)
                && (matches!(a.task.get(&w.divs[i].id), Some(Task::Reserve(_)))
                    || w.divs[i].plan_order.is_none_or(|o| o == 0)
                    || (!w.divs[i].fast && quiet(i)))
        };
        let pick = nearest(&v, a, &busy, mem, cp, p, win, false, &reserve)
            .into_iter()
            .find(|(i, _)| !spent(mem, *i, Kind::Plug, p));
        let inputs =
            json!({"hole": p, "enemy_beside": threat, "window_hours": win, "on_plan_line": false});
        match pick {
            Some((i, h)) => {
                give(
                    &mut out,
                    mem,
                    w,
                    i,
                    Kind::Plug,
                    p,
                    format!("an empty province beside {threat} enemy divisions"),
                    inputs,
                    h,
                    hour,
                );
                busy.insert(w.divs[i].id.clone(), (Intent::Man { at: p }, String::new()));
            }
            None => decline(
                &mut out,
                mem,
                hour,
                Kind::Plug,
                p,
                "no_reserve_in_time",
                inputs,
            ),
        }
    }
    out
}

#[cfg(test)]
#[path = "micro_tests.rs"]
mod tests;
