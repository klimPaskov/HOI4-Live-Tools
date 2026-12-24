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
    (n > 0.0).then_some((x / n, z / n))
}

/// Every own state on a hostile border at war (any enemy at war, not only an operation's target).
pub fn hostile_border(m: &FrontModel) -> BTreeSet<StateId> {
    m.segments
        .iter()
        .filter(|s| s.relation == Relation::War)
        .map(|s| s.own_state)
        .collect()
}

/// THE SHARES: every hostile border state at war in exactly one army's share (asserted by the
/// caller; a state with no army is returned as uncovered). An army keeps the border states it
/// stands in (the one with the most divisions there takes a state two armies stand in; no army
/// leaves its piece before its relief stands on it); a state nobody stands in goes to the
/// nearest army (by the states' centres; else the army standing in a province next to it; else
/// the army with the fewest states); an army on no border state then relieves the largest share
/// of the state nearest to it. An exclave (East Prussia) is held by the army standing there.
/// `out` are armies that cannot hold anything this hour (merged away).
pub fn border_shares(
    w: &World,
    m: &FrontModel,
    out: &BTreeSet<String>,
) -> (BTreeMap<String, BTreeSet<StateId>>, Vec<StateId>) {
    border_shares_over(w, m, out, hostile_border(m))
}

/// [`border_shares`] over a given border (`spread::lines_everywhere`: the borders no war line takes).
pub fn border_shares_over(
    w: &World,
    m: &FrontModel,
    out: &BTreeSet<String>,
    border: BTreeSet<StateId>,
) -> (BTreeMap<String, BTreeSet<StateId>>, Vec<StateId>) {
    let all: Vec<&super::world::Army> = w
        .armies
        .iter()
        .filter(|a| !a.divs.is_empty() && !out.contains(&a.name))
        .collect();
    let mut share: BTreeMap<String, BTreeSet<StateId>> = BTreeMap::new();
    if all.is_empty() {
        return (share, border.into_iter().collect());
    }
    // A COVER IS NEVER HANDED A BORDER AT WAR (live war beds: on the first war day the nearest-army
    // pick and the relief gave a Polish border state to the army covering France, standing on no
    // border at war yet; its front hold drew it there and the French cover fell from 11 divisions
    // to 4): an army whose side is the screen of a neighbour not at war takes only the border
    // states it stands in; the nearest-army pick and the relief go to the others
    let at_war: BTreeSet<String> = m
        .segments
        .iter()
        .filter(|g| g.relation == Relation::War)
        .map(|g| g.tag.clone())
        .collect();
    let sides = super::alloc::army_sides(w, &super::alloc::state_sides(m, &at_war));
    let free: Vec<&super::world::Army> = all
        .iter()
        .copied()
        .filter(|a| sides.get(&a.name) != Some(&super::alloc::Side::Screen))
        .collect();
    // (no army off the screen: every army may be picked, a state is never left without one)
    let armies = if free.is_empty() { all.clone() } else { free };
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
        let standing = all
            .iter()
            .filter(|a| a.states.get(&st).copied().unwrap_or(0) > 0)
            .max_by(|x, y| {
                (x.states[&st], std::cmp::Reverse(&x.name))
                    .cmp(&(y.states[&st], std::cmp::Reverse(&y.name)))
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
            .or_else(|| {
                armies.iter().copied().find(|a| {
                    a.states
                        .keys()
                        .any(|s| touches.get(&st).is_some_and(|t| t.contains(s)))
                })
            })
            .or_else(|| {
                armies
                    .iter()
                    .copied()
                    .min_by_key(|a| (share.get(&a.name).map_or(0, BTreeSet::len), a.name.clone()))
            });
        if let Some(a) = pick {
            share.entry(a.name.clone()).or_default().insert(st);
        }
    }
    // relief: an army on no border state takes the state nearest to it from the largest share
    for a in &armies {
        if share.get(&a.name).is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let Some(big) = share
            .iter()
            .filter(|(_, s)| s.len() >= 2)
            .max_by_key(|(n, s)| (s.len(), std::cmp::Reverse((*n).clone())))
            .map(|(n, _)| n.clone())
        else {
            continue;
        };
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
    let uncovered = border
        .iter()
        .copied()
        .filter(|s| !covered.contains(s))
        .collect();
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
        (Some(_), Some(p), Some(q)) => {
            20.0 / (1.0 + ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt() / 100.0)
        }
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
    let short = segs
        .iter()
        .any(|g| matches!((g.own_supply, g.enemy_supply), (Some(o), Some(e)) if o < e));
    // p in [0.5, 1): one more row per sixth above even (odds of 2:1 reach the third row)
    let extra = if p > 0.5 {
        ((p - 0.5) * 6.0).floor() as usize
    } else {
        0
    };
    (1 + extra).saturating_sub(usize::from(short)).max(1)
}

/// Enemy states by row from the first row, through the province graph's neighbours (row 0 is
/// the first row); without the graph the first row only.
fn rows_from(
    w: &World,
    first: &BTreeSet<StateId>,
    reach: usize,
    enemy: impl Fn(StateId) -> bool,
) -> BTreeMap<StateId, usize> {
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

/// WHAT THE ALLOCATION CHOSE FOR AN OPERATION'S FRONT, read from its `operation_shape` decision
/// rows (never recomputed here): the shape, the stretches it attacks (key -> extra attackers and
/// the divisions the stretch fits, None unread), the stretches a pocket closes on, the main axis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeRead {
    pub shape: String,
    pub attack: BTreeMap<String, (usize, Option<usize>)>,
    pub pocketed: BTreeSet<String>,
    pub main: Option<String>,
}

/// The shape rows of `alloc` for any of `enemies` (an operation against several: the first row's
/// shape, the stretches of all). None: no row (UNKNOWN to the arrows, named in their rows).
pub fn shape_read(
    alloc: Option<&super::alloc::Allocation>,
    enemies: &[String],
) -> Option<ShapeRead> {
    let a = alloc?;
    let mut out: Option<ShapeRead> = None;
    for d in a.decisions.iter().filter(|d| {
        d["kind"] == "operation_shape"
            && d["tag"]
                .as_str()
                .is_some_and(|t| enemies.iter().any(|e| e == t))
    }) {
        let shape = d["shape"].as_str().unwrap_or_default().to_string();
        let r = out.get_or_insert_with(|| ShapeRead {
            shape: shape.clone(),
            main: a.armour_axis.clone(),
            ..Default::default()
        });
        // the chosen candidate's stretches carry what each fits: [key, holders, extra, fits, foes, rate]
        let fits: BTreeMap<String, usize> = d["candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["shape"] == d["shape"])
            .flat_map(|c| c["stretches"].as_array().cloned().unwrap_or_default())
            .filter_map(|s| Some((s[0].as_str()?.to_string(), s[3].as_u64()? as usize)))
            .collect();
        for s in d["attack"].as_array().into_iter().flatten() {
            if let Some(k) = s[0].as_str() {
                let extra = s[2].as_u64().unwrap_or(0) as usize;
                r.attack.insert(
                    k.to_string(),
                    (extra, fits.get(k).copied().filter(|f| *f > 0)),
                );
            }
        }
        r.pocketed.extend(
            d["pocketed"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|k| k.as_str().map(String::from)),
        );
    }
    out
}

/// What an army's arrow does in the chosen shape (owner, "Army-level attacks": each attacking
/// army has its own arrow on the stretch the assessment says to attack; the shape decides them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// a broad advance: one arrow per army on its own attacked stretch, as deep as it carries
    Broad,
    /// the breakthrough: through the weak stretch and deep (the mobile army first)
    Breakthrough,
    /// infantry beside a breakthrough: the first row of its attacked stretch, holding the shoulders
    Shoulder,
    /// a pocket's arm: its arrow converges with the other arm's behind the pocketed stretches
    Arm,
    /// a stretch the shape does not attack (or the shape is unknown, holds or prepares): the first
    /// row only, pinning the enemy facing it
    Pin,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Broad => "broad",
            Role::Breakthrough => "breakthrough",
            Role::Shoulder => "shoulder",
            Role::Arm => "arm",
            Role::Pin => "pin",
        }
    }
}

/// An army's role, the stretches its arrow starts from and the rows the extra force adds (the
/// extra attackers over what the stretch fits: depth is force). `keys`: the army's stretches on
/// the operation's border; `breaker`: the stretch this army breaks through (one army per
/// operation in a breakthrough). The unknown it acts under, named.
pub fn army_role(
    shape: Option<&ShapeRead>,
    keys: &BTreeSet<String>,
    breaker: Option<&str>,
) -> (Role, Vec<String>, usize, Option<String>) {
    let all: Vec<String> = keys.iter().cloned().collect();
    let Some(s) = shape else {
        return (Role::Pin, all, 0, Some("UNKNOWN:shape (no operation_shape row of the allocation for this operation): the first row only".into()));
    };
    let extra = |k: &str| {
        s.attack
            .get(k)
            .and_then(|(n, f)| f.map(|f| n / f))
            .unwrap_or(0)
    };
    let attacked: Vec<String> = keys
        .iter()
        .filter(|k| s.attack.contains_key(*k) && !s.pocketed.contains(*k))
        .cloned()
        .collect();
    if attacked.is_empty() || matches!(s.shape.as_str(), "hold" | "prepare") {
        return (Role::Pin, all, 0, None);
    }
    match s.shape.as_str() {
        "spearhead" => match breaker.filter(|b| keys.contains(*b)) {
            Some(b) => (Role::Breakthrough, vec![b.to_string()], extra(b), None),
            None => (Role::Shoulder, attacked, 0, None),
        },
        "encirclement" | "broad" => {
            let e = attacked.iter().map(|k| extra(k)).max().unwrap_or(0);
            (
                if s.shape == "broad" {
                    Role::Broad
                } else {
                    Role::Arm
                },
                attacked,
                e,
                None,
            )
        }
        other => (
            Role::Pin,
            all,
            0,
            Some(format!("UNKNOWN:shape {other}: the first row only")),
        ),
    }
}

/// One candidate objective of an arrow with its inputs: row from the first row, the attacker's
/// share p of the stretch it descends from, the chance to carry every row to it (p per row), the
/// capitulation value of the states on the way (their victory points over the enemy's), the
/// expected days (a row takes 1/p days of fighting, slowed by its ground and forts), the score
/// (value x chance per day) and the ground read (None: UNKNOWN, counted as the slowest read).
#[derive(Clone, Debug, PartialEq)]
pub struct ArrowCand {
    pub state: StateId,
    pub row: usize,
    pub p: f64,
    pub chance: f64,
    pub value: f64,
    pub days: f64,
    pub forts: f64,
    pub ground: Option<f64>,
    pub score: f64,
}

impl ArrowCand {
    pub fn row_json(&self) -> Value {
        let r = |x: f64| (x * 1000.0).round() / 1000.0;
        json!({"state": self.state, "row": self.row, "p": r(self.p), "chance": r(self.chance), "value": r(self.value), "days": r(self.days),
            "forts": self.forts, "ground": self.ground.map_or(json!("UNKNOWN:movement_cost"), |g| json!(r(g))), "score": r(self.score),
            "states_per_day": r((self.row + 1) as f64 / self.days.max(f64::MIN_POSITIVE))})
    }
}

/// The ask of [`arrow_cands`]: the stretches the arrow starts from, the rows it may reach, the
/// enemies, the meeting place of a pocket's arms (Arm only) and the pocket neck's value.
pub struct ArrowAsk<'a> {
    pub segs: &'a [&'a super::front::Segment],
    pub reach: usize,
    pub enemies: &'a [String],
    pub meet: Option<(f64, f64)>,
    pub neck: &'a BTreeSet<StateId>,
    /// the pocket the neck closes (its states' value counts for a way through the neck)
    pub pocket: &'a BTreeSet<StateId>,
    /// the days a won attack takes to carry a stretch (the shapes' own model, plan `units.shapes`)
    pub days_per_stretch: f64,
}

/// THE ARROW'S CANDIDATE OBJECTIVES FROM THE ASSESSMENT (the audit: every arrow went to victory
/// points over distance, with no odds, ground, forts or enemy in it): the enemy states within the
/// reach rows of the stretches the arrow starts from, each scored by the capitulation value on
/// its way times the chance of carrying the rows to it, per expected day. An arm of a pocket
/// scores by nearness to the arms' meeting place behind the pocket instead of value.
pub fn arrow_cands(
    w: &World,
    rules: &super::odds::GroundRules,
    ask: &ArrowAsk<'_>,
) -> Vec<ArrowCand> {
    let us = w.player.as_deref();
    let enemy = |s: StateId| {
        !w.is_own(s)
            && w.states.get(&s).is_none_or(|x| {
                x.owner
                    .as_deref()
                    .is_none_or(|o| ask.enemies.iter().any(|e| e == o))
            })
    };
    // first row: each enemy state of the stretches with the best p facing it
    let mut p_of: BTreeMap<StateId, (f64, f64)> = BTreeMap::new();
    for g in ask.segs {
        for s in g.enemy_states.iter().copied().filter(|s| enemy(*s)) {
            let e = p_of.entry(s).or_insert((g.attack.p, g.attack.ratio));
            if g.attack.p > e.0 {
                *e = (g.attack.p, g.attack.ratio);
            }
        }
    }
    let total_vp: f64 = w
        .states
        .values()
        .filter(|s| {
            s.owner
                .as_deref()
                .is_some_and(|o| ask.enemies.iter().any(|e| e == o))
        })
        .map(|s| s.vp_to_take(us))
        .sum();
    let share = |s: StateId| {
        if total_vp > 0.0 {
            w.states.get(&s).map_or(0.0, |x| x.vp_to_take(us)) / total_vp
        } else {
            0.0
        }
    };
    // ground of a state: the mean movement cost of its provinces; forts: its strongest
    let mut ground: BTreeMap<StateId, (f64, usize, f64)> = BTreeMap::new();
    for p in w.provs.values() {
        let e = ground.entry(p.state).or_insert((0.0, 0, 0.0));
        if let Some(c) = p.movement_cost {
            e.0 += c;
            e.1 += 1;
        }
        e.2 = e.2.max(p.forts);
    }
    let ground_of = |s: StateId| ground.get(&s).filter(|g| g.1 > 0).map(|g| g.0 / g.1 as f64);
    let forts_of = |s: StateId| ground.get(&s).map_or(0.0, |g| g.2);
    // breadth-first through the enemy's map, each state's parent kept (the way the arrow takes)
    let mut row: BTreeMap<StateId, (usize, Option<StateId>)> =
        p_of.keys().map(|s| (*s, (0, None))).collect();
    let mut ring: Vec<StateId> = p_of.keys().copied().collect();
    for r in 1..ask.reach {
        let mut next = Vec::new();
        for s in &ring {
            for t in w.adj.get(s).into_iter().flatten().copied() {
                if !row.contains_key(&t) && enemy(t) {
                    row.insert(t, (r, Some(*s)));
                    next.push(t);
                }
            }
        }
        ring = next;
    }
    // an unread ground counts as the slowest ground read among the candidates (against the action)
    let slowest = row
        .keys()
        .filter_map(|s| ground_of(*s))
        .fold(None, |m: Option<f64>, g| Some(m.map_or(g, |m| m.max(g))));
    let mut out = Vec::new();
    for (&s, &(r, _)) in &row {
        let mut way = vec![s];
        let mut cur = s;
        while let Some(par) = row.get(&cur).and_then(|x| x.1) {
            way.push(par);
            cur = par;
        }
        let Some(&(p, ratio)) = p_of.get(&cur) else {
            continue;
        };
        // a row's days: the shapes' progress model (a won attack carries a stretch in
        // days_per_stretch at p and the force ratio, as `alloc::fight_rate`), slowed by the
        // state's ground (movement cost) and its forts (BASE_FORT_PENALTY a level, the game's define)
        let rate = p * (ratio.min(4.0) / 4.0) / ask.days_per_stretch.max(f64::MIN_POSITIVE);
        let mut days = 0.0;
        let mut blocked = rate <= 0.0;
        for t in &way {
            let fort = 1.0 + rules.fort_penalty * forts_of(*t);
            if fort <= 0.0 {
                blocked = true;
            }
            days += ground_of(*t).or(slowest).unwrap_or(1.0)
                / rate.max(f64::MIN_POSITIVE)
                / fort.max(f64::MIN_POSITIVE);
        }
        if blocked {
            continue;
        }
        let chance = p.powi((r + 1) as i32);
        let mut value: f64 = way.iter().map(|t| share(*t)).sum();
        if way.iter().any(|t| ask.neck.contains(t)) {
            value += ask.pocket.iter().map(|t| share(*t)).sum::<f64>();
        }
        let score = match (ask.meet, at(w, s)) {
            // an arm: the chance to stand nearest the meeting place (the ring closes when both
            // arms meet there: its time is the slower arm's, not this arm's next row); the hop
            // is the map's own step
            (Some((mx, mz)), Some((x, z))) => {
                let hop = hop_unit(w, ask.enemies)
                    .unwrap_or(1.0)
                    .max(f64::MIN_POSITIVE);
                chance / (1.0 + (x - mx).hypot(z - mz) / hop)
            }
            (Some(_), None) => 0.0,
            _ => value * chance / days,
        };
        out.push(ArrowCand {
            state: s,
            row: r,
            p,
            chance,
            value,
            days,
            forts: forts_of(s),
            ground: ground_of(s),
            score,
        });
    }
    out
}

/// The armies [`draw`] treats apart: those reshaped this pass (no line of their own yet) and each
/// group's mobile army on the main axis (its own front, offensive and execute beside its group's
/// holding plan).
#[derive(Clone, Copy)]
pub struct DrawArmies<'a> {
    pub reshaped: &'a BTreeSet<String>,
    pub mobile: &'a BTreeSet<String>,
    /// a cut-off part's attacking army -> its holder: the attacker takes the holder's share (the
    /// holder holds by its own stretch front and never attacks with the hold)
    pub parts: &'a BTreeMap<String, String>,
}

/// What the lines draw from beside the armies: the group plans, the allocation (its chosen shape
/// per operation) and the game's ground rules (forts).
#[derive(Clone, Copy)]
pub struct Assessed<'a> {
    pub da: DrawArmies<'a>,
    pub plans: &'a [GroupPlan],
    pub alloc: Option<&'a super::alloc::Allocation>,
    pub rules: &'a super::odds::GroundRules,
    pub shapes: &'a super::alloc::ShapeParams,
}

/// [`draw_assessed`] without an allocation: every arrow acts under an UNKNOWN shape (first row).
pub fn draw(
    ops: &[Operation],
    w: &World,
    m: &FrontModel,
    ledger: &mut Ledger,
    hour: GameHour,
    da: DrawArmies<'_>,
    plans: &[GroupPlan],
) -> (Vec<Order>, Vec<Value>) {
    let rules = super::odds::GroundRules::vanilla();
    let shapes = super::alloc::ShapeParams::default();
    draw_assessed(
        ops,
        w,
        m,
        ledger,
        hour,
        Assessed {
            da,
            plans,
            alloc: None,
            rules: &rules,
            shapes: &shapes,
        },
    )
}

/// The meeting place of a pocket's arms: the enemy states behind the pocketed stretches' first
/// row (their centre), else that row's centre. None without pocketed stretches or a place read.
fn meet_point(w: &World, m: &FrontModel, shape: Option<&ShapeRead>) -> Option<(f64, f64)> {
    let s = shape?;
    let front: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|g| s.pocketed.contains(&g.key))
        .flat_map(|g| g.enemy_states.iter().copied())
        .filter(|x| !w.is_own(*x))
        .collect();
    let behind: BTreeSet<StateId> = front
        .iter()
        .flat_map(|x| w.adj.get(x).into_iter().flatten().copied())
        .filter(|x| !front.contains(x) && !w.is_own(*x))
        .collect();
    let pts: Vec<(f64, f64)> = (if behind.is_empty() { &front } else { &behind })
        .iter()
        .filter_map(|x| at(w, *x))
        .collect();
    if pts.is_empty() {
        return None;
    }
    let n = pts.len() as f64;
    Some((
        pts.iter().map(|p| p.0).sum::<f64>() / n,
        pts.iter().map(|p| p.1).sum::<f64>() / n,
    ))
}

pub fn draw_assessed(
    ops: &[Operation],
    w: &World,
    m: &FrontModel,
    ledger: &mut Ledger,
    hour: GameHour,
    asd: Assessed<'_>,
) -> (Vec<Order>, Vec<Value>) {
    let (da, plans) = (asd.da, asd.plans);
    let reshaped = da.reshaped;
    // the armies of a group plan fight by the group's lines, not by their own; a group's mobile
    // army on the main axis is the exception (owner, "Attack width": the main attack is carried by
    // one mobile army on its own front and arrow, the group front only holds)
    let in_group: BTreeSet<String> = plans
        .iter()
        .flat_map(|p| p.armies.iter().cloned())
        .filter(|a| !da.mobile.contains(a))
        .collect();
    let group_border: BTreeSet<StateId> = plans
        .iter()
        .flat_map(|p| p.border.iter().copied())
        .collect();
    let mut orders = Vec::new();
    let mut records = Vec::new();
    let day = hour.div_euclid(DAY);
    // every hostile border state at war in exactly one army's share
    let (mut share, uncovered) = border_shares(w, m, &BTreeSet::new());
    for (att, holder) in da.parts {
        if let Some(s) = share.remove(holder) {
            share.entry(att.clone()).or_default().extend(s);
        }
    }
    {
        let mut seen: BTreeSet<StateId> = BTreeSet::new();
        for st in share.values().flatten() {
            assert!(seen.insert(*st), "border state {st} in two shares");
        }
    }
    // each army's share once a game day: the battery's row (by the last game day written, never
    // by an hour multiple: the read may skip that hour)
    if ledger.gate.get("shares").is_none_or(|d| d.0 != day) {
        ledger.gate.insert("shares".into(), (day, 0, 0));
        records
            .push(json!({"kind": "shares", "hour": hour, "shares": share, "uncovered": uncovered}));
    }
    for st in &uncovered {
        records.push(
            json!({"kind": "fault", "fault": "hostile_border_uncovered", "state": st, "hour": hour,
            "reason": "a hostile border state at war with no army to hold it"}),
        );
    }
    let at_war: BTreeSet<&String> = m
        .segments
        .iter()
        .filter(|g| g.relation == Relation::War)
        .map(|g| &g.tag)
        .collect();
    let mut drawn: BTreeSet<String> = BTreeSet::new();
    for op in ops.iter().filter(|o| o.owns() && o.kind == Kind::Land) {
        // EVERY ARMY ON THE ATTACKING SIDE ATTACKS (a live war bed: a 20-division army on the
        // target's border outside every group plan held its share with three fronts for the whole
        // war while a third of the force executed): an army in no group plan and in no group
        // with a front, whose divisions stand mostly on this operation's border (its side by its
        // own divisions: a cover of another border keeps holding), takes its own front, its
        // offensive along the axis to the war's objective and executes
        let sides = super::alloc::state_sides(m, &op.enemies.iter().cloned().collect());
        let attackers: BTreeSet<String> = w
            .armies
            .iter()
            .filter(|a| {
                !a.divs.is_empty()
                    && !in_group.contains(&a.name)
                    && share.get(&a.name).is_some_and(|f| !f.is_empty())
            })
            .filter(|a| {
                !a.group.as_ref().is_some_and(|g| {
                    w.groups
                        .iter()
                        .any(|x| &x.name == g && x.orders.iter().any(|o| o.kind == "front"))
                })
            })
            .filter(|a| super::alloc::army_side(w, a, &sides) == super::alloc::Side::Attack)
            .map(|a| a.name.clone())
            // the mobile army of this operation on the main axis (of its group plan, or standing on
            // its attacking side in a group with a front of its own) attacks on its own front and
            // arrow, to the operation's objective, although its group's front stands (the group holds)
            .chain(
                w.armies
                    .iter()
                    .filter(|a| {
                        da.mobile.contains(&a.name)
                            && !a.divs.is_empty()
                            && share.get(&a.name).is_some_and(|f| !f.is_empty())
                            && (plans
                                .iter()
                                .any(|p| p.op == op.id && p.armies.contains(&a.name))
                                || super::alloc::army_side(w, a, &sides)
                                    == super::alloc::Side::Attack)
                    })
                    .map(|a| a.name.clone()),
            )
            .collect();
        let capital = w
            .states
            .values()
            .filter(|s| {
                s.owner
                    .as_deref()
                    .is_some_and(|o| op.enemies.iter().any(|e| e == o))
            })
            .max_by(|a, b| a.vp.total_cmp(&b.vp))
            .filter(|s| s.vp > 0.0)
            .map(|s| s.id);
        // each axis its own objective: a state another army already aims at is taken last
        let mut claimed: BTreeSet<StateId> = BTreeSet::new();
        let mut armies: Vec<String> = op.armies().into_iter().collect();
        armies.extend(
            attackers
                .iter()
                .filter(|a| !op.armies().contains(*a))
                .cloned(),
        );
        // THE SHAPE DECIDES THE ARROWS (owner, "Army-level attacks"): the allocation's chosen
        // shape and stretches for this operation, each army's stretches on its border, the army
        // that breaks through (a breakthrough: the mobile army on an attacked stretch, armour on
        // the best; else the army holding the main axis) and a pocket's meeting place
        let shape = shape_read(asd.alloc, &op.enemies);
        let keys_of = |army: &str| -> BTreeSet<String> {
            share.get(army).map_or_else(BTreeSet::new, |f| {
                m.segments
                    .iter()
                    .filter(|g| {
                        g.relation == Relation::War
                            && op.enemies.contains(&g.tag)
                            && f.contains(&g.own_state)
                    })
                    .map(|g| g.key.clone())
                    .collect()
            })
        };
        let seg_p = |k: &str| m.by_key.get(k).map_or(0.0, |i| m.segments[*i].attack.p);
        let breaker: Option<(String, String)> = shape
            .as_ref()
            .filter(|s| s.shape == "spearhead")
            .and_then(|s| {
                let best_of = |keys: &BTreeSet<String>| {
                    keys.iter()
                        .filter(|k| s.attack.contains_key(*k))
                        .max_by(|a, b| seg_p(a).total_cmp(&seg_p(b)))
                        .cloned()
                };
                armies
                    .iter()
                    .filter(|a| da.mobile.contains(*a))
                    .find_map(|a| best_of(&keys_of(a)).map(|k| (a.clone(), k)))
                    .or_else(|| {
                        let best = s
                            .main
                            .clone()
                            .filter(|k| s.attack.contains_key(k))
                            .or_else(|| best_of(&s.attack.keys().cloned().collect()))?;
                        armies
                            .iter()
                            .find(|a| keys_of(a).contains(&best))
                            .map(|a| (a.clone(), best))
                    })
            });
        let meet = shape
            .as_ref()
            .filter(|s| s.shape == "encirclement")
            .and_then(|s| meet_point(w, m, Some(s)));
        // the operation's aim for its mobile army (ops::mobile_aim: the neck, the ground a stall
        // answer reinforces, or away from a closed pocket): its arrow is drawn to it
        let aim = super::ops::mobile_aim(op, w, m, da.mobile).map(|x| x.0);
        for army in armies {
            let Some(&ai) = w.army_index.get(&army) else {
                continue;
            };
            let a = &w.armies[ai];
            let Some(facing) = share.get(&army).filter(|f| !f.is_empty()).cloned() else {
                continue;
            };
            // THE ARMY'S DAY (one row a game day per army of an operation): its front, its arrows,
            // its objective, its divisions, executing or why not; a later audit counts these
            if !drawn.contains(&army)
                && ledger
                    .gate
                    .get(&format!("army_day:{army}"))
                    .is_none_or(|d| d.0 != day)
            {
                ledger.gate.insert(format!("army_day:{army}"), (day, 0, 0));
                let objective = ledger
                    .sent
                    .get(&format!("army:{army}|offensive"))
                    .and_then(|s| {
                        s.cause
                            .rsplit(':')
                            .next()
                            .and_then(|c| c.parse::<StateId>().ok())
                    });
                records.push(army_day_row(
                    w,
                    a,
                    &op.id,
                    hour,
                    objective,
                    in_group.contains(&army),
                ));
            }
            if a.divs.is_empty()
                || reshaped.contains(&army)
                || drawn.contains(&army)
                || in_group.contains(&army)
            {
                continue;
            }
            // the front holds its whole share against every enemy at war there; the offensive
            // goes only against the operation's enemies
            let enemies: Vec<&String> = at_war
                .iter()
                .copied()
                .filter(|e| {
                    m.segments.iter().any(|s| {
                        s.relation == Relation::War && &s.tag == *e && facing.contains(&s.own_state)
                    })
                })
                .collect();
            if enemies.is_empty() || !enemies.iter().any(|e| op.enemies.contains(e)) {
                continue;
            }
            // with a group plan standing, the war is fought by it and the attacking armies outside
            // it; the others hold
            if !plans.is_empty() && !attackers.contains(&army) {
                continue;
            }
            drawn.insert(army.clone());
            let front_here = a.orders.iter().filter(|o| o.kind == "front").find(|o| {
                o.states.is_empty()
                    || o.states.iter().any(|s| {
                        facing.contains(s)
                            || m.segments
                                .iter()
                                .any(|g| g.own_state == *s && op.enemies.contains(&g.tag))
                    })
            });
            // an offensive still has work while a state it aims at is not ours
            let live = |o: &super::world::PlanOrder| {
                o.states.is_empty() || o.states.iter().any(|s| !w.is_own(*s))
            };
            // AN OFFENSIVE THE READ NEVER SHOWS IS NOT STANDING: one counted applied a game day ago
            // and still not in the armies read was not drawn (a live bed: the stretch holder's
            // offensive answered Diverged and was held as standing while the army executed a bare
            // front for twenty days); its objective is refused for the army and the next is drawn
            let okey_sent = format!("army:{army}|offensive");
            let shown = a.orders.iter().any(|o| o.kind == "offensive" && live(o))
                || front_here.is_some_and(|f| f.children.iter().any(live));
            if !shown {
                if let Some(s) = ledger
                    .sent
                    .get(&okey_sent)
                    .filter(|s| s.state == SentState::Applied && hour - s.hour >= SETTLE)
                    .cloned()
                {
                    let st = s
                        .cause
                        .rsplit(':')
                        .next()
                        .and_then(|x| x.parse::<StateId>().ok());
                    if let Some(st) = st {
                        ledger
                            .refused_objectives
                            .entry(army.clone())
                            .or_default()
                            .insert(st);
                    }
                    ledger.sent.remove(&okey_sent);
                    records.push(json!({"kind": "fault", "fault": "offensive_not_drawn", "code": "offensive_not_drawn", "army": army, "operation": op.id,
                        "hour": hour, "sent": s.hour, "state": st, "executing": a.executing,
                        "reason": "the army's offensive was taken as applied a game day ago and the armies read shows none: its objective is refused for the army and the next is drawn"}));
                }
            }
            // (an attacker's offensive read back counts as standing, as a group's does, while the
            // read may still lag the answer: a game day)
            let applied_off = attackers.contains(&army)
                && ledger.sent.get(&okey_sent).is_some_and(|s| {
                    s.state == SentState::Applied
                        && hour - s.hour < SETTLE
                        && s.cause
                            .rsplit(':')
                            .next()
                            .and_then(|x| x.parse::<StateId>().ok())
                            .is_some_and(|o| !w.is_own(o))
                });
            let mut offensive = a.orders.iter().any(|o| o.kind == "offensive" && live(o))
                || front_here.is_some_and(|f| f.children.iter().any(live))
                || applied_off;
            // a stalled axis: its objective not taken in the days the odds give it (one day per
            // even chance: 1/p days at the attacker's share p on the army's segments, at least
            // two); its objective is handed on (the neighbour may take it) and it draws the next
            let p_here = {
                let g: Vec<f64> = m
                    .segments
                    .iter()
                    .filter(|g| g.relation == Relation::War && facing.contains(&g.own_state))
                    .map(|g| g.attack.p)
                    .collect();
                if g.is_empty() {
                    0.5
                } else {
                    g.iter().sum::<f64>() / g.len() as f64
                }
            };
            // AN ARROW IS JUDGED BY ITS OWN EXPECTATION (no redraw before it fell behind it: the
            // churn audit found half the attack division-days of a war lost to our own redraws):
            // an arrow drawn with an expected time to its objective stalls only past that time
            let arrow_h = ledger.gate.get(&format!("arrow:{army}")).copied();
            let allowed_h = match (arrow_h, ledger.sent.get(&format!("army:{army}|offensive"))) {
                (Some((_, exp_h, obj)), Some(s))
                    if s.cause
                        .rsplit(':')
                        .next()
                        .and_then(|x| x.parse::<usize>().ok())
                        == Some(obj) =>
                {
                    GameHour::from(exp_h)
                }
                _ => ((1.0 / p_here.max(0.05)).ceil().max(2.0) * DAY as f64) as GameHour,
            };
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
                    let obj = sent
                        .cause
                        .rsplit(':')
                        .next()
                        .and_then(|x| x.parse::<StateId>().ok());
                    let ran_from = ledger
                        .executing_since
                        .get(&army)
                        .copied()
                        .unwrap_or(hour)
                        .max(sent.hour);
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
            // THE ARROW FROM THE ASSESSMENT (owner, "Army-level attacks"; the audit: every arrow
            // went to victory points over distance with no odds, ground, forts or enemy in it):
            // the army's role in the chosen shape gives the stretches its arrow starts from and
            // its depth; each state within reach is scored by the capitulation value on its way
            // times the chance of carrying the rows to it, per expected day (ground and forts)
            let (role, from_keys, extra_rows, role_unknown) = army_role(
                shape.as_ref(),
                &keys_of(&army),
                breaker
                    .as_ref()
                    .filter(|b| b.0 == army)
                    .map(|b| b.1.as_str()),
            );
            let aimed = aim.as_ref().filter(|x| x.army == army);
            // the aimed mobile army goes narrow and deep: a pocket's arm to the neck, else a breakthrough
            let role = match aimed {
                Some(x) if x.why == "close" => Role::Arm,
                Some(_) => Role::Breakthrough,
                None => role,
            };
            // THE ARMOUR'S SPEARHEAD BESIDE BROAD INFANTRY FRONTS (owner, live stream: "why can't
            // we draw normal battleplans?"): in a broad advance the mobile army no aim sends goes
            // narrow through the stretch of its share the assessment gives the best odds (the
            // weakest defence), its front still holding the rest; the infantry armies advance broad
            let (role, from_keys) = match spearhead_stretch(
                role,
                da.mobile.contains(&army),
                &from_keys,
                &seg_p,
            ) {
                Some(k) => {
                    records.push(json!({"kind": "armour_spearhead", "army": army, "operation": op.id, "hour": hour, "chosen": k,
                        "inputs": {"stretches": from_keys.iter().map(|k| json!([k, (seg_p(k) * 1000.0).round() / 1000.0])).collect::<Vec<_>>(),
                            "shape": shape.as_ref().map(|s| s.shape.clone())},
                        "reason": "the mobile army of a broad advance goes narrow through its stretch with the best attack odds; the infantry beside it stays broad"}));
                    (Role::Breakthrough, vec![k])
                }
                None => (role, from_keys),
            };
            // THE AIM AND THE DRAW READ THE SAME REFUSALS (a war: the arm was aimed at a neck state
            // the game had refused for it, the draw fell back to the war's objective, the aim took
            // that for off-aim and cancelled the arm's only offensive: 4 days with no offensive):
            // the aim's targets are the ones the army may still be sent to; none left, the lines
            // choose, with a row naming the refused targets
            let refused_now: BTreeSet<StateId> = ledger
                .refused_objectives
                .get(&army)
                .cloned()
                .unwrap_or_default();
            let aim_to: Vec<StateId> = aimed
                .map(|x| {
                    x.to.iter()
                        .copied()
                        .filter(|s| !refused_now.contains(s) && Some(*s) != stalled)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(x) = aimed.filter(|x| !x.to.is_empty() && aim_to.is_empty()) {
                if ledger
                    .gate
                    .get(&format!("aim_refused:{army}"))
                    .is_none_or(|d| d.0 != day)
                {
                    ledger
                        .gate
                        .insert(format!("aim_refused:{army}"), (day, 0, 0));
                    records.push(json!({"kind": "mobile_aim_refused", "army": army, "operation": op.id, "hour": hour, "chosen": "lines_choose",
                        "inputs": {"to": x.to, "refused": refused_now, "stalled": stalled, "aim": x.why},
                        "reason": "every target of the arm's aim is refused for it or stalled: the lines choose its objective and its standing offensive is kept"}));
                }
            }
            // its standing offensive is drawn anew when it aims elsewhere than the operation asks
            if let (Some(x), true) = (aimed, offensive) {
                let obj = ledger
                    .sent
                    .get(&format!("army:{army}|offensive"))
                    .and_then(|s| {
                        s.cause
                            .rsplit(':')
                            .next()
                            .and_then(|c| c.parse::<StateId>().ok())
                    });
                let off_aim = obj.is_none_or(|o| {
                    (!aim_to.is_empty() && !aim_to.contains(&o)) || x.avoid.contains(&o)
                });
                if off_aim {
                    offensive = false;
                    records.push(json!({"kind": "mobile_aim_redraw", "army": army, "operation": op.id, "hour": hour, "chosen": x.why,
                        "inputs": {"objective_sent": obj, "to": x.to, "avoid": x.avoid},
                        "reason": "the mobile army's offensive aims elsewhere than the operation asks: drawn again to the aim"}));
                }
            }
            // THE AIMED ARMY HOLDS ONE LIVE OFFENSIVE (a war audit: the closing arm ended a war with
            // 12 offensives, 5 at one state, none of them completed; each new arrow of the game's
            // plan was drawn beside the old one and split its divisions): one stacked beside the
            // kept one is cancelled at once; a superseded one only in the pass its successor is
            // drawn, ahead of it (four wars: cancelled with no successor drawn, the arm stood with
            // no offensive for days), never stacked and never leaving the arm without one
            // EVERY ARMY, not only the aimed arm (a war: an infantry army's stalled arrow was
            // succeeded by a new one drawn beside it; the stall answer redrew 3-7 times a war)
            let mut superseded: Vec<(String, Sent, Value, Order)> = Vec::new();
            {
                let standing: Vec<(i64, Vec<StateId>)> = a
                    .orders
                    .iter()
                    .filter(|o| o.kind == "offensive")
                    .chain(
                        front_here
                            .iter()
                            .flat_map(|f| f.children.iter())
                            .filter(|o| o.kind == "offensive"),
                    )
                    .filter(|o| live(o))
                    .map(|o| (o.id, o.states.clone()))
                    .collect();
                let keep = offensive
                    .then(|| {
                        ledger.sent.get(&okey_sent).and_then(|s| {
                            s.cause
                                .rsplit(':')
                                .next()
                                .and_then(|c| c.parse::<StateId>().ok())
                        })
                    })
                    .map(|obj| superseded_keep(&standing, obj));
                let gone: Vec<i64> = stacked_gone(&standing, keep, aimed.is_some());
                for id in &gone {
                    let key = format!("army:{army}|delete:{id}");
                    if ledger.sent.contains_key(&key) {
                        continue;
                    }
                    let cause = format!("{}:arrow:remove:{id}", op.id);
                    let oid = format!("u:{hour}:{:016x}", control::fxhash(&key));
                    let sent = Sent {
                        hour,
                        cause: cause.clone(),
                        state: SentState::Pending,
                        order_id: oid.clone(),
                    };
                    let row = json!({"kind": if aimed.is_some() { "mobile_arm_cancel" } else { "arrow_superseded_cancel" }, "army": army,
                        "operation": op.id, "hour": hour, "chosen": "hoi4_army_plan",
                        "args": {"army": army, "delete_order": id}, "aim": aimed.map(|x| x.why),
                        "inputs": {"standing": standing.iter().map(|s| json!([s.0, s.1])).collect::<Vec<_>>(), "kept": keep.flatten(),
                            "objective_sent": ledger.sent.get(&okey_sent).map(|s| s.cause.clone()), "to": aim_to, "avoid": aimed.map(|x| x.avoid.clone()),
                            "successor": keep.is_none()},
                        "reason": if keep.is_none() { "the army's offensive is superseded: cancelled in the pass its successor is drawn, ahead of it" }
                            else { "the army holds one live offensive: one beside the kept one is cancelled, never stacked" }});
                    let order = Order {
                        id: oid,
                        lane: LANE,
                        tool: "hoi4_army_plan".into(),
                        args: json!({"army": army, "delete_order": id}),
                        objects: vec![format!("army:{army}")],
                        cause,
                        value: 3.5,
                        expect: None,
                        undoes: vec![],
                    };
                    if keep.is_some() {
                        ledger.sent.insert(key, sent);
                        records.push(row);
                        orders.push(order);
                    } else {
                        superseded.push((key, sent, row, order));
                    }
                }
            }
            let segs_from: Vec<&super::front::Segment> = m
                .segments
                .iter()
                .filter(|g| from_keys.contains(&g.key))
                .collect();
            let own_supply: Vec<f64> = segs_from.iter().filter_map(|g| g.own_supply).collect();
            let supply_unread = own_supply.len() < segs_from.len();
            let mut unknown: Vec<String> = role_unknown.into_iter().collect();
            if supply_unread {
                unknown.push("UNKNOWN:own_supply on a stretch of the arrow: one row less".into());
            }
            // the supply picture of the axis (theatre::axis_bound) is not in the lines' world
            unknown
                .push("UNKNOWN:axis_bound (the supply picture is not read into the lines)".into());
            let reach = match role {
                Role::Pin | Role::Shoulder => 1,
                _ => (depth_rows(&segs_from) + extra_rows)
                    .saturating_sub(usize::from(supply_unread))
                    .max(1),
            };
            let pocket: BTreeSet<StateId> = op
                .pocket
                .as_ref()
                .map(|p| p.neck.iter().copied().collect())
                .unwrap_or_default();
            let pocket_states: BTreeSet<StateId> = op
                .pocket
                .as_ref()
                .map(|p| p.states.iter().copied().collect())
                .unwrap_or_default();
            let ac = arrow_cands(
                w,
                asd.rules,
                &ArrowAsk {
                    segs: &segs_from,
                    reach,
                    enemies: &op.enemies,
                    meet: if role == Role::Arm { meet } else { None },
                    neck: &pocket,
                    pocket: &pocket_states,
                    days_per_stretch: asd.shapes.days_per_stretch,
                },
            );
            let mut rows: BTreeMap<StateId, usize> = ac.iter().map(|c| (c.state, c.row)).collect();
            let by_state: BTreeMap<StateId, &ArrowCand> = ac.iter().map(|c| (c.state, c)).collect();
            // our own states the enemy holds next to the piece: retakes, first priority
            let me = w.player.as_deref();
            for (st, t) in &w.touch {
                let ours = me.is_some() && w.states.get(st).and_then(|x| x.owner.as_deref()) == me;
                if ours && !w.is_own(*st) && t.iter().any(|o| facing.contains(o)) {
                    rows.insert(*st, 0);
                }
            }
            let prior: BTreeSet<StateId> = op
                .axes
                .iter()
                .filter(|x| x.armies.contains(&army))
                .flat_map(|x| x.objectives.iter().copied())
                .collect();
            let retake = |st: StateId| {
                me.is_some() && w.states.get(&st).and_then(|x| x.owner.as_deref()) == me
            };
            let score = |st: StateId| by_state.get(&st).map_or(0.0, |c| c.score);
            // A STATE THE GAME REFUSED AS THIS ARMY'S OBJECTIVE is never its objective again, nor
            // in its line (a live bed: the line [72, 762, 87] drawn five times, 72 refused)
            let okey = format!("army:{army}|offensive");
            if let Some(sv) = ledger.sent.get(&okey) {
                if let SentState::Refused(c) = &sv.state {
                    let game = c.contains("not_applied")
                        || c.starts_with("diverged")
                        || c == "action_diverged"
                        || c.contains("invalid_target");
                    if let (true, Some(st)) = (
                        game,
                        sv.cause
                            .rsplit(':')
                            .next()
                            .and_then(|x| x.parse::<StateId>().ok()),
                    ) {
                        ledger
                            .refused_objectives
                            .entry(army.clone())
                            .or_default()
                            .insert(st);
                    }
                }
            }
            let refused: BTreeSet<StateId> = ledger
                .refused_objectives
                .get(&army)
                .cloned()
                .unwrap_or_default();
            let mut cands: Vec<(StateId, usize)> = rows
                .iter()
                .map(|(s, r)| (*s, *r))
                .filter(|(s, _)| Some(*s) != stalled && !refused.contains(s))
                .collect();
            if let Some(x) = aimed {
                // the aim's states (within reach or not: the arrow goes there), never a refused one
                let aim_to: Vec<StateId> = aim_to
                    .iter()
                    .copied()
                    .filter(|s| !refused.contains(s))
                    .collect();
                if !aim_to.is_empty() {
                    cands.retain(|(s, _)| aim_to.contains(s));
                    if cands.is_empty() {
                        cands = aim_to
                            .iter()
                            .map(|s| (*s, rows.get(s).copied().unwrap_or(0)))
                            .collect();
                    }
                }
                cands.retain(|(s, _)| !x.avoid.contains(s));
            }
            // dropping a stalled objective never leaves the army without one: the war's
            // objective (the capital), else the stalled one again
            let mut fallback_why = None;
            if cands.is_empty() {
                if let Some(o) = war_objective(w, m, &op.enemies).or(stalled) {
                    fallback_why = Some(if stalled.is_some() {
                        "its only objective was marked stalled: the war's objective instead"
                    } else {
                        "no state across its piece: the war's objective"
                    });
                    cands.push((o, rows.get(&o).copied().unwrap_or(0)));
                }
            }
            // A retake first, then the reachable state of most value per row of cost (a live bed:
            // nine per-army lines at border states by victory points, none toward the capital, so
            // the capital's pull is in the value; five later wars: the nearest state to the
            // capital first sent every offensive at one state, and the other states of points
            // stood untaken at the end)
            // (now: a retake, then the most value times chance per expected day; the route's
            // objectives only break ties)
            cands.sort_by(|x, y| {
                (
                    claimed.contains(&x.0),
                    !retake(x.0),
                    -score(x.0),
                    !prior.contains(&x.0),
                    x.1,
                    x.0,
                )
                    .partial_cmp(&(
                        claimed.contains(&y.0),
                        !retake(y.0),
                        -score(y.0),
                        !prior.contains(&y.0),
                        y.1,
                        y.0,
                    ))
                    .unwrap()
            });
            // NO ARROW WITHOUT DIVISIONS BEHIND IT (a live war: an army was sent three offensives,
            // all answered applied, while its front read 0 divisions and 0 on the line: its one
            // division had been moved off to recover): a front the read shows carrying no division
            // gets no offensive and no execute. Its divisions idle and out of battle take it again
            // by the front drawn anew; divisions on their way elsewhere (a recovery, a transfer)
            // are waited for. The row carries what was read.
            let unmanned = front_here.is_some_and(unmanned_front);
            let idle: Vec<&str> = a
                .divs
                .iter()
                .map(|i| &w.divs[*i])
                .filter(|d| d.plan_order.is_none() && d.heading.is_none() && !d.in_combat)
                .map(|d| d.id.as_str())
                .collect();
            if unmanned
                && ledger
                    .gate
                    .get(&format!("unmanned:{army}"))
                    .is_none_or(|d| d.0 != day)
            {
                ledger.gate.insert(format!("unmanned:{army}"), (day, 0, 0));
                records.push(json!({"kind": "offensive_withheld", "army": army, "operation": op.id, "hour": hour, "members": a.divs.len(),
                    "front_divisions": 0, "on_line": 0, "idle": idle, "states": a.states, "chosen": if idle.is_empty() { "wait" } else { "front_again" },
                    "reason": "the army's front carries no division: no offensive or execute goes; idle divisions take the front drawn again, divisions on their way elsewhere are waited for"}));
            }
            if unmanned && idle.is_empty() {
                continue;
            }
            let mut arrow_row: Option<Value> = None;
            let mut arrow_gate: Option<(u32, usize)> = None;
            let (tool, args, kind, why) = if front_here.is_none() || unmanned {
                let against: Value = if enemies.len() == 1 {
                    json!(enemies[0])
                } else {
                    json!(enemies)
                };
                (
                    "hoi4_army_front",
                    json!({"army": army, "against": against, "own_states": facing.iter().take(64).collect::<Vec<_>>()}),
                    "front".to_string(),
                    format!(
                        "{}: a front on its share of the border with {} ({} own states)",
                        op.id,
                        enemies
                            .iter()
                            .map(|e| e.as_str())
                            .collect::<Vec<_>>()
                            .join(","),
                        facing.len()
                    ),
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
                // (a breakthrough or a pocket's arm goes narrow: its objective alone, deep)
                let narrow = matches!(role, Role::Breakthrough | Role::Arm);
                let mut line: Vec<StateId> = cands
                    .iter()
                    .filter(|(s, r)| *r == row && (*s == obj || (!narrow && !claimed.contains(s))))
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
                // THE ARROW'S DECISION ROW: army, role in the shape, stretch, objective with its
                // odds, ground, forts, value and expected days, the supply read, the runner-up
                let chosen = by_state.get(&obj);
                let exp_days = chosen.map(|c| c.days);
                arrow_row = Some(
                    json!({"kind": "army_arrow", "army": army, "operation": op.id, "group": a.group, "hour": hour,
                    "shape": shape.as_ref().map(|s| s.shape.clone()), "role": role.name(), "stretch": from_keys, "reach": reach, "extra_rows": extra_rows,
                    "objective": obj, "row": row, "line": line, "retake": retake(obj), "chosen": chosen.map(|c| c.row_json()),
                    "runner_up": cands.iter().skip(1).find_map(|(s, _)| by_state.get(s)).map(|c| c.row_json()),
                    "expected_days": exp_days.map(|d| (d * 1000.0).round() / 1000.0),
                    "states_per_day": exp_days.map(|d| ((row + 1) as f64 / d.max(f64::MIN_POSITIVE) * 1000.0).round() / 1000.0),
                    "supply": {"own": if own_supply.is_empty() { json!("UNKNOWN:own_supply") } else { json!(own_supply.iter().sum::<f64>() / own_supply.len() as f64) },
                        "enemy": segs_from.iter().filter_map(|g| g.enemy_supply).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x))))},
                    "candidates": ac.len(), "unknown": unknown}),
                );
                if let Some(d) = exp_days {
                    let h = (d * DAY as f64).ceil().clamp(0.0, f64::from(u32::MAX)) as u32;
                    arrow_gate = Some((h, obj as usize));
                }
                (
                    "hoi4_army_offensive",
                    args,
                    "offensive".to_string(),
                    format!("{}: the {} arrow into state {obj} (score {:.3}{}{}, row {} of a reach of {reach}) across {} states", op.id, role.name(),
                        score(obj), if capital == Some(obj) { ", the capital" } else { "" },
                        if pocket.contains(&obj) { ", the pocket's neck" } else { "" }, row + 1, line.len()),
                )
            } else {
                // its live line's targets are its own: no other army aims there
                for o in a
                    .orders
                    .iter()
                    .filter(|o| o.kind == "offensive")
                    .chain(front_here.iter().flat_map(|f| f.children.iter()))
                {
                    claimed.extend(o.states.iter().copied());
                }
                // an attacker outside the group plans executes its own offensive at once (the
                // control step's execute follows the allocation's attack tasks, which the group
                // plans' armies take first)
                if attackers.contains(&army) && !a.executing {
                    let key = format!("army:{army}|execute");
                    let cause = format!("{}:attacker_execute", op.id);
                    if ledger.may_send_judged_by_world(&key, &cause, hour, EXECUTE_SETTLE) {
                        let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                        ledger.sent.insert(
                            key,
                            Sent {
                                hour,
                                cause: cause.clone(),
                                state: SentState::Pending,
                                order_id: id.clone(),
                            },
                        );
                        let args = json!({"army": army, "execute": true});
                        records.push(json!({"kind": "battle_line", "operation": op.id, "hour": hour, "chosen": "hoi4_army_plan", "args": args, "attacker": true,
                            "reason": format!("{}: {army} stands on the attacking side outside every group plan: it executes its own offensive", op.id)}));
                        orders.push(Order {
                            id,
                            lane: LANE,
                            tool: "hoi4_army_plan".into(),
                            args,
                            objects: vec![format!("army:{army}")],
                            cause,
                            value: 4.0,
                            expect: None,
                            undoes: vec![],
                        });
                    }
                }
                continue;
            };
            let key = format!("army:{army}|{kind}");
            // an offensive's cause is its objective: a taken objective's next one goes out in
            // the same hour (a different cause), never the same one twice within its settle
            let cause = if kind == "offensive" {
                format!("{}:offensive:{}", op.id, args["state_id"])
            } else {
                format!("{}:{kind}:day{day}", op.id)
            };
            let last = ledger.sent.get(&key).map(|s| format!("{:?}", s.state));
            let next_objective =
                kind == "offensive" && ledger.sent.get(&key).is_some_and(|s| s.cause != cause);
            if !next_objective && !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
                continue;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key,
                Sent {
                    hour,
                    cause: cause.clone(),
                    state: SentState::Pending,
                    order_id: id.clone(),
                },
            );
            records.push(json!({"kind": "battle_line", "operation": op.id, "hour": hour, "chosen": tool, "args": args,
                "reason": why, "last": last, "share": facing, "candidates": cands, "reach": reach}));
            records.extend(arrow_row);
            if let Some((h, obj)) = arrow_gate {
                ledger.gate.insert(format!("arrow:{army}"), (hour, h, obj));
            }
            // the superseded offensive goes ahead of its successor, in this pass only
            if kind == "offensive" {
                for (key, sent, row, order) in superseded {
                    ledger.sent.insert(key, sent);
                    records.push(row);
                    orders.push(order);
                }
            }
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
        // WHILE A GROUP'S PLAN STANDS NO ARMY OF THAT GROUP GETS A FRONT OF ITS OWN (a live bed:
        // six group armies took their own fronts and left the roots with all their divisions;
        // the roots carrying the offensive fell to 0): an army in a group with a front holds by
        // that front, wherever its share lies
        let grouped = w
            .army_index
            .get(army)
            .and_then(|i| w.armies[*i].group.as_ref())
            .is_some_and(|g| {
                w.groups
                    .iter()
                    .any(|x| &x.name == g && x.orders.iter().any(|o| o.kind == "front"))
            });
        if grouped || (in_group.contains(army) && facing.is_subset(&group_border)) {
            continue;
        }
        // ... and that hold covers only the other border: one form per state, never the group's
        let rest: BTreeSet<StateId>;
        let facing = if in_group.contains(army) {
            rest = facing
                .iter()
                .copied()
                .filter(|s| !group_border.contains(s))
                .collect();
            &rest
        } else {
            facing
        };
        let Some(&ai) = w.army_index.get(army) else {
            continue;
        };
        let a = &w.armies[ai];
        let enemies: Vec<&String> = at_war
            .iter()
            .copied()
            .filter(|e| {
                m.segments.iter().any(|s| {
                    s.relation == Relation::War && &s.tag == *e && facing.contains(&s.own_state)
                })
            })
            .collect();
        if a.divs.is_empty() || enemies.is_empty() {
            continue;
        }
        if a.orders.iter().any(|o| {
            o.kind == "front"
                && (o.states.is_empty() || o.states.iter().any(|s| facing.contains(s)))
        }) {
            continue;
        }
        let key = format!("army:{army}|front");
        let cause = format!("hold:front:day{day}");
        if !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
            records.push(json!({"kind": "fault", "fault": "army_without_front", "army": army, "hour": hour, "share": facing,
                "reason": "at war with divisions and a share of the border, no front yet (its order waits for the read)"}));
            continue;
        }
        let against: Value = if enemies.len() == 1 {
            json!(enemies[0])
        } else {
            json!(enemies)
        };
        let args = json!({"army": army, "against": against, "own_states": facing.iter().take(64).collect::<Vec<_>>()});
        let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
        ledger.sent.insert(
            key,
            Sent {
                hour,
                cause: cause.clone(),
                state: SentState::Pending,
                order_id: id.clone(),
            },
        );
        records.push(json!({"kind": "battle_line", "hour": hour, "chosen": "hoi4_army_front", "args": args, "hold": true,
            "reason": format!("a hold: {army} holds its share of the border ({} states) against {}", facing.len(),
                enemies.iter().map(|e| e.as_str()).collect::<Vec<_>>().join(","))}));
        orders.push(Order {
            id,
            lane: LANE,
            tool: "hoi4_army_front".into(),
            args,
            objects: vec![format!("army:{army}")],
            cause,
            value: 3.0,
            expect: None,
            undoes: vec![],
        });
    }
    // an army with divisions and no share at war (a reserve no plan names): a fault row
    if !at_war.is_empty() {
        for a in w.armies.iter().filter(|a| {
            !a.divs.is_empty()
                && !share.contains_key(&a.name)
                && !reshaped.contains(&a.name)
                && !in_group.contains(&a.name)
        }) {
            if !a.orders.iter().any(|o| o.kind == "front") {
                records.push(json!({"kind": "fault", "fault": "army_without_front", "army": a.name, "hour": hour,
                    "reason": "at war with divisions and no piece of the border"}));
            }
        }
    }
    records.extend(mobile_effect(w, ledger, hour, da.mobile, &drawn));
    records.extend(arrows_effect(w, ledger, hour));
    (orders, records)
}

/// THE MOBILE ARMY'S EFFECT, ONE ROW A GAME DAY (an order counts by its effect in the game: the
/// first game of the mobile army massed twelve fast divisions that ended the war on the wrong
/// border, and nothing said where they stood): each mobile army's divisions, the fast ones, the
/// states they stand in, how many stand in states an enemy at war owns, its own front, arrow and
/// execute as read, whether this hour's lines drew it as an attacker, and whether it advances
/// (more divisions in enemy-owned states than at its last row; null with no earlier row: UNKNOWN).
pub fn mobile_effect(
    w: &World,
    ledger: &mut Ledger,
    hour: GameHour,
    mobile: &BTreeSet<String>,
    drawn: &BTreeSet<String>,
) -> Vec<Value> {
    let day = hour.div_euclid(DAY);
    let mut out = Vec::new();
    for name in mobile {
        let key = format!("mobile_effect:{name}");
        let prev = ledger.gate.get(&key).copied();
        if prev.is_some_and(|d| d.0 == day) {
            continue;
        }
        let Some(a) = w.army_index.get(name).map(|i| &w.armies[*i]) else {
            out.push(json!({"kind": "mobile_army_effect", "army": name, "hour": hour, "read": false, "reason": "the mobile army is not in the armies read"}));
            continue;
        };
        let enemy_owned = |s: StateId| {
            w.states
                .get(&s)
                .and_then(|x| x.owner.as_deref())
                .map(|o| w.enemies.contains(o))
        };
        let divs: Vec<&super::world::Div> = a.divs.iter().map(|i| &w.divs[*i]).collect();
        let in_enemy = divs
            .iter()
            .filter(|d| d.state.and_then(enemy_owned) == Some(true))
            .count();
        // a state whose owner is not read: UNKNOWN, named
        let owner_unread = divs
            .iter()
            .filter(|d| d.state.is_none() || d.state.and_then(enemy_owned).is_none())
            .count();
        let fast_in_enemy = divs
            .iter()
            .filter(|d| d.role.fast() && d.state.and_then(enemy_owned) == Some(true))
            .count();
        let front = a.orders.iter().find(|o| o.kind == "front");
        let arrow = a
            .orders
            .iter()
            .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
            .filter(|o| o.kind == "offensive")
            .map(|o| o.divisions.max(o.division_ids.len() as u32))
            .max();
        let advancing = prev.map(|p| in_enemy > p.2);
        ledger.gate.insert(key, (day, 0, in_enemy));
        out.push(json!({"kind": "mobile_army_effect", "army": name, "group": a.group, "hour": hour, "read": true,
            "divisions": divs.len(), "fast": divs.iter().filter(|d| d.role.fast()).count(), "states": a.states,
            "in_enemy_owned": in_enemy, "fast_in_enemy_owned": fast_in_enemy, "owner_unread": owner_unread,
            "previous_in_enemy_owned": prev.map(|p| p.2), "advancing": advancing,
            "own_front": front.is_some(), "front_divisions": front.map(|f| f.divisions), "own_arrow_divisions": arrow,
            "executing": a.executing, "drawn_as_attacker": drawn.contains(name),
            "unknown": if prev.is_none() { json!(["advancing (no earlier row)"]) } else { json!([]) }}));
    }
    out
}

/// EACH ARROW AGAINST ITS EXPECTATION, ONE ROW A GAME DAY (owner, "Army-level attacks": a war bed
/// counts the arrows that advance as predicted): every army arrow drawn with an expected time to
/// its objective (`army_arrow` rows) is `taken_in_time` or `taken_late` the day its objective is
/// ours (then it leaves the count), else `on_track` while within its expected days, `overdue`
/// past them. The read lags the take by at most a game day.
pub fn arrows_effect(w: &World, ledger: &mut Ledger, hour: GameHour) -> Vec<Value> {
    let day = hour.div_euclid(DAY);
    if ledger
        .gate
        .get("arrows_effect")
        .is_some_and(|d| d.0.div_euclid(DAY) == day)
    {
        return vec![];
    }
    let arrows: Vec<(String, (GameHour, u32, usize))> = ledger
        .gate
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("arrow:").map(|a| (a.to_string(), *v)))
        .collect();
    if arrows.is_empty() {
        return vec![];
    }
    ledger
        .gate
        .insert("arrows_effect".into(), (hour, 0, arrows.len()));
    let mut rows = Vec::new();
    let mut count: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (army, (sent, exp_h, obj)) in arrows {
        let elapsed = (hour - sent) as f64 / DAY as f64;
        let expected = f64::from(exp_h) / DAY as f64;
        let taken = StateId::try_from(obj).is_ok_and(|o| w.is_own(o));
        let status = match (taken, elapsed <= expected) {
            (true, true) => "taken_in_time",
            (true, false) => "taken_late",
            (false, true) => "on_track",
            (false, false) => "overdue",
        };
        let a = w.army_index.get(&army).map(|i| &w.armies[*i]);
        // a taken objective, or an army no longer read, leaves the count
        let status = if a.is_none() && !taken {
            "army_gone"
        } else {
            status
        };
        if taken || a.is_none() {
            ledger.gate.remove(&format!("arrow:{army}"));
        }
        *count.entry(status).or_default() += 1;
        rows.push(json!({"army": army, "objective": obj, "elapsed_days": (elapsed * 100.0).round() / 100.0, "expected_days": (expected * 100.0).round() / 100.0,
            "status": status, "executing": a.map(|a| a.executing), "read": a.is_some()}));
    }
    vec![
        json!({"kind": "army_arrows_effect", "hour": hour, "arrows": rows, "count": count,
        "as_predicted": count.get("taken_in_time").copied().unwrap_or(0) + count.get("on_track").copied().unwrap_or(0)}),
    ]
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
    /// the game hour by which the operation should have won (its row's deadline from the attack
    /// start, else the assessment's)
    pub deadline: Option<GameHour>,
    /// prepared ahead of a dated declaration: no war yet, nothing executes
    pub ahead: bool,
    /// the armies of the group that cover another border (their own divisions stand mostly
    /// on a screen): while any, no group order goes (a group front takes every army)
    pub covers: Vec<String>,
    /// prepared ahead: when its execute goes (set by the lane from the plan's dated declaration)
    pub execute_ahead: Option<ExecuteAhead>,
}

/// When a plan prepared ahead of a dated declaration executes: in time for the declaration, so
/// that its divisions move in the declaring hour (the winning runs executed before the war; a
/// live bed executed half a day into it with none of the group's divisions executing at the
/// declaration). The declaration rule reads the target prepared only once this execute applies.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecuteAhead {
    /// the plan's dated declaration on the operation's enemies (game hour), when one
    pub declare_at: Option<GameHour>,
    /// the planning cap in use and its gain a game day (the game's defines, or the plan's cap)
    pub planning_cap: f64,
    pub planning_gain: f64,
}

/// What a group plan's operation and the front model read for it this hour: the operation's
/// phase and its own lines, the attack odds on the group's border at the planning it has.
#[derive(Clone, Debug, PartialEq)]
pub struct WarRead {
    /// the operation still waits in Prepare (its start rule has not passed)
    pub prepare: bool,
    /// an operation the executor computed for a war it found (no plan row behind it)
    pub computed: bool,
    /// the best attack odds (mean enemy) of the group's border segments against its enemies, and
    /// the planning they were read at; None: no segment read
    pub odds: Option<(super::odds::Odds, f64)>,
    /// the operation's attack line (the plan's `units.front.attack_confidence`)
    pub attack_line: f64,
    pub rules: super::odds::GroundRules,
    /// the lowest supply share an attack is started at (the operation's own line)
    pub min_supply: f64,
    /// the mean own supply of the group's border segments, when read
    pub supply: Option<f64>,
}

impl WarRead {
    /// The odds now, and those of the same attack with its planning gone (a new drawing).
    pub fn odds_now_and_redrawn(&self) -> Option<(f64, f64)> {
        self.odds.map(|(o, planning)| {
            (
                o.p,
                super::odds::at_planning(&o, planning, 0.0, &self.rules).p,
            )
        })
    }

    /// Whether the odds read clear the attack line (None: not read).
    pub fn clears_line(&self) -> Option<bool> {
        self.odds.map(|(o, _)| o.p >= self.attack_line)
    }
}

/// The group plans of the hour with the war read each was drawn from (by group).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupPlans {
    pub plans: Vec<GroupPlan>,
    pub read: BTreeMap<String, WarRead>,
    /// each group's mobile army on the main axis: once its own offensive reads with divisions the
    /// group's own offensive goes no more (the group holds)
    pub mobile: BTreeSet<String>,
    /// the divisions an operation's stall answer orders now (its movers and the spent it rotates
    /// out): ops::stall_pass is their one hand, the force read never takes them
    pub stall_held: BTreeSet<String>,
}

impl GroupPlans {
    /// Plans with no war read (a replay of the armies read alone): no gate reads anything.
    pub fn of(plans: &[GroupPlan]) -> GroupPlans {
        GroupPlans {
            plans: plans.to_vec(),
            read: BTreeMap::new(),
            mobile: BTreeSet::new(),
            stall_held: BTreeSet::new(),
        }
    }
}

impl std::ops::Deref for GroupPlans {
    type Target = Vec<GroupPlan>;
    fn deref(&self) -> &Vec<GroupPlan> {
        &self.plans
    }
}

impl std::ops::DerefMut for GroupPlans {
    fn deref_mut(&mut self) -> &mut Vec<GroupPlan> {
        &mut self.plans
    }
}

impl<'a> IntoIterator for &'a GroupPlans {
    type Item = &'a GroupPlan;
    type IntoIter = std::slice::Iter<'a, GroupPlan>;
    fn into_iter(self) -> Self::IntoIter {
        self.plans.iter()
    }
}

/// The war read of one operation's group on its border.
fn war_read(
    op: &Operation,
    m: &FrontModel,
    enemies: &[String],
    border: &BTreeSet<StateId>,
) -> WarRead {
    let segs: Vec<&super::front::Segment> = m
        .segments
        .iter()
        .filter(|s| border.contains(&s.own_state) && enemies.contains(&s.tag))
        .collect();
    let odds = segs
        .iter()
        .filter(|s| s.attack_mean.route != "none" && s.attack_mean.p.is_finite())
        .max_by(|a, b| a.attack_mean.p.total_cmp(&b.attack_mean.p))
        .map(|s| (s.attack_mean, s.planning));
    let sup: Vec<f64> = segs.iter().filter_map(|s| s.own_supply).collect();
    WarRead {
        prepare: op.phase == super::ops::Phase::Prepare,
        computed: op.id.starts_with("computed:"),
        odds,
        attack_line: op.params.attack_line,
        rules: op.params.rules.clone(),
        min_supply: op.params.min_supply,
        supply: (!sup.is_empty()).then(|| sup.iter().sum::<f64>() / sup.len() as f64),
    }
}

/// Whether a plan prepared ahead executes now, and why: from the dated declaration less the hours
/// an execute takes to read back (the plan's chronology holds: never earlier, whatever the
/// planning reads; the declaration rule waits for the execute).
pub fn execute_ahead_due(p: &GroupPlan, hour: GameHour) -> Option<String> {
    let e = p.execute_ahead.as_ref()?;
    let at = e.declare_at?;
    (hour >= at - EXECUTE_SETTLE).then(|| {
        format!("the plan's declaration is dated hour {at}: the plan executes from {EXECUTE_SETTLE} hours before it (an execute's read-back), so its divisions move in the declaring hour")
    })
}

/// The objective that ends the war: the target's state of most victory points it still controls
/// (its capital), else the enemy state across the border with the highest value.
pub(super) fn war_objective(w: &World, m: &FrontModel, enemies: &[String]) -> Option<StateId> {
    // the enemy's state with the most victory points still to take (by its provinces'
    // controllers: a live probe's offensives ended on the capital's line with the war not won,
    // and the capital's state was still the enemy's by the state read), nearest the border
    // first among equals (lowest id as the last tie)
    let us = w.player.as_deref();
    let theirs = |s: &&super::world::StateInfo| {
        s.owner
            .as_deref()
            .is_some_and(|o| enemies.iter().any(|e| e == o))
            && s.vp_to_take(us) > 0.0
    };
    let near = |s: StateId| -> f64 {
        let Some((x, z)) = at(w, s) else {
            return f64::MAX;
        };
        m.segments
            .iter()
            .filter(|g| g.relation == Relation::War)
            .filter_map(|g| at(w, g.own_state))
            .map(|(a, b)| (a - x).hypot(b - z))
            .fold(f64::MAX, f64::min)
    };
    if let Some(s) = w.states.values().filter(theirs).max_by(|a, b| {
        a.vp_to_take(us)
            .total_cmp(&b.vp_to_take(us))
            .then(near(b.id).total_cmp(&near(a.id)))
            .then(b.id.cmp(&a.id))
    }) {
        return Some(s.id);
    }
    m.segments
        .iter()
        .filter(|g| g.relation == Relation::War && enemies.contains(&g.tag))
        .flat_map(|g| g.enemy_states.iter().copied())
        .filter(|s| !w.is_own(*s))
        .max_by(|a, b| {
            objective_value(w, *a, None)
                .total_cmp(&objective_value(w, *b, None))
                .then(b.cmp(a))
        })
}

/// The map's own step between the enemies' states: the median distance from each of their states
/// to its nearest other one (the reads' centres). A hop of an objective's cost is one such step.
fn hop_unit(w: &World, enemies: &[String]) -> Option<f64> {
    let pts: Vec<(f64, f64)> = w
        .states
        .values()
        .filter(|s| {
            s.owner
                .as_deref()
                .is_some_and(|o| enemies.iter().any(|e| e == o))
        })
        .filter_map(|s| at(w, s.id))
        .collect();
    let mut nn: Vec<f64> = pts
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            pts.iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, q)| (p.0 - q.0).hypot(p.1 - q.1))
                .filter(|d| *d > 0.0)
                .min_by(f64::total_cmp)
        })
        .collect();
    if nn.is_empty() {
        return None;
    }
    nn.sort_by(f64::total_cmp);
    Some(nn[nn.len() / 2])
}

/// AN OBJECTIVE'S VALUE PER EXPECTED COST: its victory points still to take over one plus the hops
/// from the nearest of `from` (the group's own border states). Without a place for the group or
/// a step for the map, the points alone; a state the reads place nowhere is worth nothing here.
fn value_per_cost(
    w: &World,
    s: &super::world::StateInfo,
    from: &[(f64, f64)],
    unit: Option<f64>,
) -> f64 {
    let v = s.vp_to_take(w.player.as_deref());
    let (Some(u), false) = (unit.filter(|u| *u > 0.0), from.is_empty()) else {
        return v;
    };
    let Some((x, z)) = at(w, s.id) else {
        return 0.0;
    };
    let d = from
        .iter()
        .map(|(a, b)| (a - x).hypot(b - z))
        .fold(f64::MAX, f64::min);
    v / (1.0 + d / u)
}

/// THE GROUP'S NEXT OBJECTIVE, beyond its own front: the group's own objective while it stands
/// (one per group, chosen by `group_plans`), else the enemy state of most victory points per
/// expected cost from the group's border, the states other groups go for last; never a state the
/// game's answer took out for this group. When every province still to take there lies on the
/// group's own line (the game draws no offensive to a province on the line: a live probe's capital
/// stood on it for eleven days), the objective is the enemy state BEHIND it, farther from our
/// border, which takes it in passing. A group's offensive carries this one objective (the game
/// refuses a group's offensive with a states list). Returns (state_id, why).
pub(super) fn next_objective(
    w: &World,
    p: &GroupPlan,
    line: &BTreeSet<super::world::ProvId>,
    out: Option<&BTreeMap<StateId, String>>,
    others: &BTreeSet<StateId>,
) -> Option<(StateId, String)> {
    let us = w.player.as_deref();
    let enemy = |s: StateId| {
        !w.is_own(s)
            && w.states
                .get(&s)
                .and_then(|x| x.owner.as_deref())
                .is_some_and(|o| p.enemies.iter().any(|e| e == o))
    };
    let taken_out = |s: StateId| out.is_some_and(|o| o.contains_key(&s));
    let pts: Vec<(f64, f64)> = p.border.iter().filter_map(|s| at(w, *s)).collect();
    let dist = |s: StateId| -> f64 {
        let Some((x, z)) = at(w, s) else {
            return f64::MAX;
        };
        pts.iter()
            .map(|(a, b)| (a - x).hypot(b - z))
            .fold(f64::MAX, f64::min)
    };
    // the group's near step (no points of its own, chosen on the way to a deeper state: see
    // `near_step`) stands while the enemy holds it and part of it lies off our line
    if let Some(o) = p.objective.filter(|o| {
        enemy(*o) && !taken_out(*o) && w.states.get(o).is_some_and(|x| x.vp_to_take(us) <= 0.0)
    }) {
        if w.provs
            .values()
            .any(|q| q.state == o && !line.contains(&q.id))
        {
            return Some((
                o,
                format!("state {o}, the group's near step within the rows its attack carries"),
            ));
        }
    }
    let unit = hop_unit(w, &p.enemies);
    let mut cands: Vec<(bool, bool, f64, &super::world::StateInfo)> = w
        .states
        .values()
        .filter(|s| enemy(s.id) && !taken_out(s.id) && s.vp_to_take(us) > 0.0)
        .map(|s| {
            (
                Some(s.id) != p.objective,
                others.contains(&s.id),
                value_per_cost(w, s, &pts, unit),
                s,
            )
        })
        .collect();
    cands.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(b.2.total_cmp(&a.2))
            .then(a.3.id.cmp(&b.3.id))
    });
    for (_, _, value, c) in cands {
        if c.vp_beyond(us, line) > 0.0 {
            return Some((
                c.id,
                format!(
                    "state {} with {} victory points still to take ({value:.2} per hop of cost)",
                    c.id,
                    c.vp_to_take(us)
                ),
            ));
        }
        let d0 = dist(c.id);
        let mut behind: Vec<StateId> = w
            .adj
            .get(&c.id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|s| enemy(*s) && !taken_out(*s) && dist(*s) > d0 && dist(*s) < f64::MAX)
            .collect();
        if behind.is_empty() {
            continue;
        }
        behind.sort_by(|a, b| {
            let v = |s: &StateId| w.states.get(s).map_or(0.0, |x| x.vp_to_take(us));
            v(b).total_cmp(&v(a))
                .then(dist(*b).total_cmp(&dist(*a)))
                .then(a.cmp(b))
        });
        let head = behind[0];
        return Some((head,
            format!("state {}'s {} victory points still to take lie on our own line: the offensive goes to the enemy state behind it, {head}, and takes it in passing", c.id, c.vp_to_take(us))));
    }
    None
}

/// NEAR OBJECTIVES FIRST (campaign game 6: one arrow of 71 divisions at the capital-pulled state
/// four rows deep stood at progress 0 of 1 for 45 days, 7-10 attacks a day): a group's objective
/// lies within the rows its attack can carry (`depth_rows` from the odds and supply of its own
/// border's segments); when the chosen state lies deeper, the state in reach nearest it, the
/// deepest row first, is the objective now, and the next is chosen once it falls. Without the
/// province graph the first row is the reach.
pub(super) fn near_step(
    w: &World,
    m: &FrontModel,
    enemies: &[String],
    own: Option<&BTreeSet<StateId>>,
    deep: StateId,
) -> StateId {
    let Some(own) = own else { return deep };
    let held = |s: StateId| {
        !w.is_own(s)
            && w.states
                .get(&s)
                .and_then(|x| x.controller.as_deref().or(x.owner.as_deref()))
                .is_some_and(|o| enemies.iter().any(|e| e == o))
    };
    let segs: Vec<&super::front::Segment> = m
        .segments
        .iter()
        .filter(|g| own.contains(&g.own_state) && enemies.contains(&g.tag))
        .collect();
    let first: BTreeSet<StateId> = segs
        .iter()
        .flat_map(|g| g.enemy_states.iter().copied())
        .filter(|s| held(*s))
        .collect();
    if first.is_empty() {
        return deep;
    }
    let rows = rows_from(w, &first, depth_rows(&segs), held);
    if rows.contains_key(&deep) {
        return deep;
    }
    let Some(target) = at(w, deep) else {
        return deep;
    };
    let us = w.player.as_deref();
    rows.iter()
        .filter_map(|(s, r)| at(w, *s).map(|(x, z)| (*s, *r, (x - target.0).hypot(z - target.1))))
        .min_by(|a, b| {
            a.2.total_cmp(&b.2)
                .then(b.1.cmp(&a.1))
                .then_with(|| {
                    let v = |s: StateId| w.states.get(&s).map_or(0.0, |x| x.vp_to_take(us));
                    v(b.0).total_cmp(&v(a.0))
                })
                .then(a.0.cmp(&b.0))
        })
        .map_or(deep, |x| x.0)
}

/// The active land operations' group plans: each operation at war with its target takes the army
/// group with the most divisions standing on that border (one operation per group; the
/// operation with the most own divisions on its border chooses first). An operation with no
/// group left waits (its armies hold their borders). `prev`: each group's objective as last
/// chosen (kept while still enemy-held).
pub fn group_plans(
    ops: &[Operation],
    w: &World,
    m: &FrontModel,
    prev: &BTreeMap<String, StateId>,
) -> GroupPlans {
    let mut cand: Vec<(u32, &Operation, Vec<String>, BTreeSet<StateId>)> = Vec::new();
    for op in ops.iter().filter(|o| o.owns() && o.kind == Kind::Land) {
        let enemies: Vec<String> = op
            .enemies
            .iter()
            .filter(|e| {
                m.segments
                    .iter()
                    .any(|g| (op.ahead || g.relation == Relation::War) && &g.tag == *e)
            })
            .cloned()
            .collect();
        if enemies.is_empty() {
            continue;
        }
        let border: BTreeSet<StateId> = m
            .segments
            .iter()
            .filter(|g| (op.ahead || g.relation == Relation::War) && enemies.contains(&g.tag))
            .map(|g| g.own_state)
            .collect();
        let on: u32 = w
            .armies
            .iter()
            .map(|a| {
                a.states
                    .iter()
                    .filter(|(s, _)| border.contains(s))
                    .map(|(_, k)| *k)
                    .sum::<u32>()
            })
            .sum();
        cand.push((on, op, enemies, border));
    }
    cand.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    // a group's divisions on a border; its home is the operation's border it stands on most (a
    // group never leaves its home border for another operation's)
    let on = |g: &super::world::Group, border: &BTreeSet<StateId>| -> u32 {
        g.armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .map(|a| {
                a.states
                    .iter()
                    .filter(|(s, _)| border.contains(s))
                    .map(|(_, k)| *k)
                    .sum::<u32>()
            })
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
    let mut out = GroupPlans {
        stall_held: ops
            .iter()
            .filter_map(|o| o.stall.as_ref())
            .flat_map(|sa| sa.movers.iter().chain(sa.rotated.keys()).cloned())
            .collect(),
        ..Default::default()
    };
    for (_, op, enemies, border) in cand {
        // a group most of whose border divisions cover another neighbour with divisions across
        // is that border's screen, never the operation's group
        let sides = super::alloc::state_sides(m, &enemies.iter().cloned().collect());
        // (each army by its own divisions: a group holding a cover beside its attackers is in the
        // operation, its covers named, and takes no group order until the structure splits it)
        let side_armies = |g: &super::world::Group, side: super::alloc::Side| -> Vec<String> {
            g.armies
                .iter()
                .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                .filter(|a| !a.divs.is_empty() && super::alloc::army_side(w, a, &sides) == side)
                .map(|a| a.name.clone())
                .collect()
        };
        let screen =
            |g: &super::world::Group| side_armies(g, super::alloc::Side::Attack).is_empty();
        // the covers that hold the group's front: armies standing mostly on another neighbour's
        // border with divisions across, war or not (a live bed: at the war's first read the
        // second enemy had not declared yet; a front then would have taken its cover)
        let hot = &sides;
        let covers_of = |g: &super::world::Group| -> Vec<String> {
            g.armies
                .iter()
                .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                .filter(|a| {
                    !a.divs.is_empty()
                        && super::alloc::army_side(w, a, hot) == super::alloc::Side::Screen
                })
                .map(|a| a.name.clone())
                .collect()
        };
        // EVERY GROUP STANDING ON THE OPERATION'S BORDER ATTACKS UNDER IT (a live war bed: three
        // groups on one enemy's border, the plan given to one at a time as their divisions on the
        // border changed; the group left behind kept a front and an offensive of 25 divisions
        // that never executed for 30 days): each group whose home is this border takes a plan,
        // the largest first; the border is shared out so their fronts adjoin (each state to the
        // group with most divisions on it, the states no group stands on to the largest), and
        // every group goes for the one objective that ends the war
        let mut mine: Vec<(u32, &super::world::Group)> = w
            .groups
            .iter()
            .filter(|g| !taken.contains(&g.name) && home.get(&g.name) == Some(&op.id) && !screen(g))
            .map(|g| (on(g, &border), g))
            .filter(|(n, _)| *n > 0)
            .collect();
        mine.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
        let on_state = |g: &super::world::Group, s: StateId| -> u32 {
            g.armies
                .iter()
                .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                .map(|a| a.states.get(&s).copied().unwrap_or(0))
                .sum()
        };
        let mut share: BTreeMap<String, BTreeSet<StateId>> = BTreeMap::new();
        for s in &border {
            let holder = mine
                .iter()
                .map(|(_, g)| (on_state(g, *s), *g))
                .filter(|(n, _)| *n > 0)
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.name.cmp(&a.1.name)))
                .map(|(_, g)| g)
                .or(mine.first().map(|(_, g)| *g));
            if let Some(g) = holder {
                share.entry(g.name.clone()).or_default().insert(*s);
            }
        }
        // a group on the border that leads on no state of it takes the states it stands on from
        // their holder while the holder keeps one
        for (_, g) in &mine {
            if share.contains_key(&g.name) {
                continue;
            }
            let mut got = BTreeSet::new();
            for s in border.iter().copied().filter(|s| on_state(g, *s) > 0) {
                if let Some((_, from)) = share
                    .iter_mut()
                    .find(|(_, v)| v.contains(&s) && v.len() > 1)
                {
                    from.remove(&s);
                    got.insert(s);
                }
            }
            if !got.is_empty() {
                share.insert(g.name.clone(), got);
            }
        }
        // EACH GROUP ITS OWN OBJECTIVE (five live wars: every group's offensive went for the
        // capital's state while the other states of victory points stood untaken at the end): a
        // group keeps its objective while the enemy still holds points there (an offensive is
        // never re-sent for a choice made again); the others choose, the largest first, the
        // enemy state of most victory points per expected cost from their own border that no
        // group goes for yet; with none left, the war's objective
        let us = w.player.as_deref();
        let open = |s: StateId| {
            w.states.get(&s).is_some_and(|x| {
                x.owner
                    .as_deref()
                    .is_some_and(|o| enemies.iter().any(|e| e == o))
                    && x.vp_to_take(us) > 0.0
            })
        };
        let unit = hop_unit(w, &enemies);
        let mut claimed: BTreeSet<StateId> = BTreeSet::new();
        let mut chosen: BTreeMap<String, StateId> = BTreeMap::new();
        for (_, g) in &mine {
            if let Some(s) = prev
                .get(&g.name)
                .copied()
                .filter(|s| open(*s) && !claimed.contains(s))
            {
                claimed.insert(s);
                chosen.insert(
                    g.name.clone(),
                    near_step(w, m, &enemies, share.get(&g.name), s),
                );
            }
        }
        for (_, g) in &mine {
            if chosen.contains_key(&g.name) {
                continue;
            }
            let from: Vec<(f64, f64)> = share
                .get(&g.name)
                .into_iter()
                .flatten()
                .filter_map(|s| at(w, *s))
                .collect();
            let best = w
                .states
                .values()
                .filter(|s| open(s.id) && !claimed.contains(&s.id))
                .map(|s| (value_per_cost(w, s, &from, unit), s.id))
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
            if let Some((_, s)) = best {
                claimed.insert(s);
                chosen.insert(
                    g.name.clone(),
                    near_step(w, m, &enemies, share.get(&g.name), s),
                );
            }
        }
        let war_obj = war_objective(w, m, &enemies);
        let deadline = Some(
            op.attack_start.unwrap_or(op.started)
                + op.deadline_days
                    .unwrap_or(super::assess::AssessParams::default().deadline_days)
                    * DAY,
        );
        for (_, g) in mine {
            taken.insert(g.name.clone());
            let armies: BTreeSet<String> = g
                .armies
                .iter()
                .filter(|a| {
                    w.army_index
                        .get(*a)
                        .is_some_and(|i| !w.armies[*i].divs.is_empty())
                })
                .cloned()
                .collect();
            let Some(own) = share.remove(&g.name) else {
                continue;
            };
            if armies.is_empty() {
                continue;
            }
            let objective = chosen.get(&g.name).copied().or(war_obj);
            out.read
                .insert(g.name.clone(), war_read(op, m, &enemies, &own));
            out.plans.push(GroupPlan {
                op: op.id.clone(),
                group: g.name.clone(),
                objective,
                enemies: enemies.clone(),
                armies,
                border: own,
                deadline,
                ahead: op.ahead,
                covers: covers_of(g),
                execute_ahead: None,
            });
        }
    }
    out
}

/// Whether the group's plan executes: its root front reads executing (a live bed: the armies'
/// own flags stay false under an executing group root), or every army of the group does.
pub fn group_executing(w: &World, p: &GroupPlan) -> bool {
    // a group with root fronts is judged by them alone (a live war bed: the group's root with its
    // offensive never executed while each of its armies read executing its own front; the group
    // was taken as executing and no execute was sent for 30 days): the roots that carry an
    // offensive all execute, else (none carries one) any root executes
    let roots: Vec<&super::world::PlanOrder> = w
        .groups
        .iter()
        .filter(|g| g.name == p.group)
        .flat_map(|g| g.orders.iter())
        .filter(|o| o.kind == "front")
        .collect();
    if !roots.is_empty() {
        let with_off: Vec<&&super::world::PlanOrder> = roots
            .iter()
            .filter(|o| o.children.iter().any(|c| c.kind == "offensive"))
            .collect();
        // ... and every arrow under them that holds divisions executes too (two live Poland beds:
        // a new arrow under the executing front read executing false with 39 and 44 divisions for
        // days; the group was taken as executing and its execute, which restarts the card for
        // unexecuted arrows, never went)
        let arrows_run = with_off
            .iter()
            .flat_map(|o| o.children.iter())
            .filter(|c| c.kind == "offensive" && c.divisions > 0)
            .all(|c| c.executing);
        return if with_off.is_empty() {
            roots.iter().any(|o| o.executing)
        } else {
            arrows_run && with_off.iter().all(|o| o.executing)
        };
    }
    p.armies
        .iter()
        .all(|a| w.army_index.get(a).is_some_and(|i| w.armies[*i].executing))
}

/// Whether the group holds a front on the target's border.
pub fn group_front(w: &World, p: &GroupPlan) -> bool {
    w.groups
        .iter()
        .filter(|g| g.name == p.group)
        .flat_map(|g| g.orders.iter())
        .any(|o| o.kind == "front")
}

/// Whether a group arrow is live for this operation: an offensive with target states, not all
/// ours, and not all known to belong to another country than the operation's enemies.
/// (only an offensive into this operation's enemies: a live bed's group kept an offensive into
/// another enemy from an earlier operation, and it counted as this war's) An owner the World has
/// not read counts as the enemy's (a live Poland bed, war day 1: the group's executing
/// 44-division arrow at Warsaw was judged ended, removed and replaced; the arrow into another
/// enemy is told apart only by an owner read, the same test the removal of such arrows uses).
fn arrow_live(w: &World, p: &GroupPlan, o: &super::world::PlanOrder) -> bool {
    let other = |s: &StateId| {
        w.states
            .get(s)
            .and_then(|x| x.owner.as_deref())
            .is_some_and(|ow| !p.enemies.iter().any(|e| e == ow))
    };
    o.kind == "offensive"
        && !o.states.is_empty()
        && o.states.iter().any(|s| !w.is_own(*s))
        && !o.states.iter().all(other)
}

/// The group's live offensive targets (an offensive whose states are not all ours).
pub fn group_offensive(w: &World, p: &GroupPlan) -> Option<Vec<StateId>> {
    group_arrows(w, &p.group)
        .into_iter()
        .find(|o| arrow_live(w, p, o))
        .map(|o| o.states.clone())
}

/// THE OBJECTIVE ABOUT TO FALL (a Polish war bed: the group's state objective fell and its next
/// offensive came days later, the group standing without an arrow meanwhile): a live arrow whose
/// every target state not yet ours reads no enemy division in it and our divisions standing in it
/// (an undefended state nobody has entered is not falling). A count not read (None) is UNKNOWN:
/// not falling. Returns the inputs per target state when it falls.
fn arrow_falling(w: &World, p: &GroupPlan, o: &super::world::PlanOrder) -> Option<Value> {
    if !arrow_live(w, p, o) {
        return None;
    }
    let us = w.player.as_deref();
    let mut rows = Vec::new();
    for s in o.states.iter().filter(|s| !w.is_own(**s)) {
        let st = w.states.get(s)?;
        let enemy = st.enemy_divs?;
        let vp = st.vp_to_take(us);
        let ours = w.divs.iter().filter(|d| d.state == Some(*s)).count();
        if enemy > 0.0 || ours == 0 {
            return None;
        }
        rows.push(json!({"state": s, "enemy_divisions": enemy, "vp_to_take": vp, "own_divisions_in": ours}));
    }
    (!rows.is_empty()).then(|| json!({"arrow": o.id, "divisions": o.divisions, "states": rows}))
}

/// What the group's arrows read and what `arrow_live` judged of each: the record of a decision
/// that a group has no live offensive (its target states' owner, controller and ours).
fn arrows_read(w: &World, p: &GroupPlan) -> Value {
    Value::Array(
        group_arrows(w, &p.group)
            .into_iter()
            .map(|o| {
                let states: Vec<Value> = o.states.iter().map(|s| {
                    let st = w.states.get(s);
                    json!({"state": s, "owner": st.and_then(|x| x.owner.clone()), "controller": st.and_then(|x| x.controller.clone()), "own": w.is_own(*s)})
                }).collect();
                json!({"id": o.id, "divisions": o.divisions, "executing": o.executing, "states": states, "live": arrow_live(w, p, o)})
            })
            .collect(),
    )
}

/// Hours after a group's arrow was drawn before its divisions are judged (the read that carries
/// the new arrow comes a pass or two after the post).
const ARROW_READ: GameHour = 2;

/// Every offensive arrow of the group's plan, top level or under its fronts.
fn group_arrows<'a>(w: &'a World, g: &str) -> Vec<&'a super::world::PlanOrder> {
    w.groups
        .iter()
        .filter(|x| x.name == g)
        .flat_map(|x| x.orders.iter())
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .filter(|o| o.kind == "offensive")
        .collect()
}

/// BREAK BEFORE MAKE (a live bed: 55 of 56 group offensives came back without divisions: each
/// new arrow went onto a front whose divisions an older arrow still held, the game made the new
/// one empty and the older one, to go "once it stands", never went). Every arrow of the group goes
/// in the one pass, its removals ordered ahead of the new arrow: when `all` (a new arrow is about
/// to be drawn) the empty ones and those no longer live, else only the empty ones. The orders of a pass run in sequence, so the
/// new arrow follows on a clear field in the same pass and the next objective loses no game hour
/// to the clearing. True when no arrow is left that blocks a drawing (a removal from an earlier
/// pass not yet answered, or one the game refused while the arrow holds divisions); nothing is
/// judged while the group's last arrow is still fresh.
fn arrow_clear(
    w: &World,
    ledger: &mut Ledger,
    p: &GroupPlan,
    hour: GameHour,
    all: bool,
    orders: &mut Vec<Order>,
    records: &mut Vec<Value>,
) -> bool {
    let g = &p.group;
    let gobj = format!("group:{g}");
    if ledger
        .sent
        .get(&format!("{gobj}|offensive"))
        .is_some_and(|s| s.state == SentState::Pending || hour - s.hour < ARROW_READ)
    {
        return false;
    }
    // A MANNED ARROW INTO THE ENEMY STAYS (a live Poland bed: the group's executing 44-division
    // arrow at Warsaw was removed on war day 1 before the next arrow was drawn, and each stall
    // re-plan removed the next one: attacks fell from 6 a day to 1, 6 provinces taken against 25):
    // with `all` only the empty arrows and those whose targets are ours or another country's go;
    // a manned live arrow is replaced by the re-plan only once its successor stands in the read
    let arrows: Vec<(i64, u32)> = group_arrows(w, g)
        .iter()
        .filter(|a| {
            a.divisions == 0 || (all && (!arrow_live(w, p, a) || arrow_falling(w, p, a).is_some()))
        })
        .map(|a| (a.id, a.divisions))
        .collect();
    let mut blocked = false;
    for (id, divisions) in &arrows {
        let key = format!("{gobj}|delete:{id}");
        match ledger.sent.get(&key) {
            // sent in this pass (ahead of any drawing in the same orders); an earlier pass's
            // removal not yet answered holds the drawing
            Some(s) if s.state == SentState::Pending => blocked |= s.hour != hour,
            None => {
                let cause = format!("{}:arrow:remove:{id}", p.op);
                let oid = format!("u:{hour}:{:016x}", control::fxhash(&key));
                ledger.sent.insert(
                    key,
                    Sent {
                        hour,
                        cause: cause.clone(),
                        state: SentState::Pending,
                        order_id: oid.clone(),
                    },
                );
                records.push(json!({"kind": "battle_line", "operation": p.op, "hour": hour, "chosen": "hoi4_army_plan", "group_plan": true,
                    "args": {"army": g, "delete_order": id}, "divisions": divisions,
                    "reason": if *divisions == 0 { format!("{}: the arrow {id} holds no division: removed", p.op) }
                        else { format!("{}: the arrow {id} holds {divisions} divisions and its targets are ours or no enemy's: removed before the group's new arrow is drawn (a new arrow beside it is made empty)", p.op) }}));
                orders.push(Order {
                    id: oid,
                    lane: LANE,
                    tool: "hoi4_army_plan".into(),
                    args: json!({"army": g, "delete_order": id}),
                    objects: vec![format!("army_group:{g}")],
                    cause,
                    value: 3.5,
                    expect: None,
                    undoes: vec![],
                });
            }
            Some(s) => {
                // a removal the game took counts as done (the read follows); one it refused, or
                // one still shown a game day after, is a fault row once
                let refused = matches!(s.state, SentState::Refused(_));
                if refused || hour - s.hour >= SETTLE {
                    if let std::collections::btree_map::Entry::Vacant(e) =
                        ledger.sent.entry(format!("{gobj}|delete_fault:{id}"))
                    {
                        e.insert(Sent {
                            hour,
                            cause: "fault".into(),
                            state: SentState::Refused("fault".into()),
                            order_id: String::new(),
                        });
                        records.push(json!({"kind": "fault", "fault": "arrow_not_removed", "code": "arrow_not_removed", "operation": p.op, "group": g,
                            "hour": hour, "order": id, "reason": "the arrow's removal was refused or the read still shows it a game day later"}));
                    }
                }
                if refused && *divisions > 0 {
                    blocked = true;
                }
            }
        }
    }
    !blocked
}

/// The cause a group's new arrow is drawn under, once the field is clear: the cause itself the
/// first time, `:redraw` the second (the first came back empty or went), then a fault row
/// offensive_no_divisions and no further arrow from that front, for any objective, until the
/// group's front line changes (`front`: its provinces).
/// Which arrows of the group hold divisions when a drawing is judged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Manned {
    /// no live arrow of the group holds a division
    No,
    /// only an arrow from before the drawings (a stalled one the re-plan replaces) holds them
    Beside,
    /// an arrow of the last drawing holds them
    Drawn,
}

fn arrow_cause(
    ledger: &mut Ledger,
    p: &GroupPlan,
    hour: GameHour,
    base: &str,
    front: &BTreeSet<super::world::ProvId>,
    manned: Manned,
    records: &mut Vec<Value>,
) -> Option<String> {
    // the drawing not yet judged (pending, or taken less than a game day ago): its own cause,
    // which the send rule holds
    let okey = format!("group:{}|offensive", p.group);
    if ledger.sent.get(&okey).is_some_and(|s| {
        s.cause.starts_with(base)
            && (s.state == SentState::Pending
                || (s.state == SentState::Applied && hour - s.hour < SETTLE))
    }) {
        return ledger.sent.get(&okey).map(|s| s.cause.clone());
    }
    // HELD PER GROUP AND FRONT (a live Poland bed: a group on a one-province front re-sent its
    // offensive 53 times, every answer "its own path search found no way", because the stop was
    // per cause and the objective rotated between three states): after the fault row nothing is
    // drawn from the same front line; a changed line is a new situation and the count restarts
    let sig = control::fxhash(&format!("{front:?}"));
    // an arrow of the group holds divisions (the last drawing took): the count starts afresh
    if manned == Manned::Drawn {
        ledger.arrow_held.remove(&p.group);
        ledger
            .arrow_draws
            .insert(p.group.clone(), (base.to_string(), 0, sig));
    }
    match ledger.arrow_held.get(&p.group) {
        Some(h) if *h == sig => return None,
        Some(_) => {
            ledger.arrow_held.remove(&p.group);
            ledger.arrow_draws.remove(&p.group);
            records.push(json!({"kind": "arrow_hold_ended", "operation": p.op, "group": p.group, "hour": hour, "cause": base,
                "reason": "the group's front line changed since the game left its drawings empty: arrows are drawn again"}));
        }
        None => {}
    }
    // the count runs per front line, not per cause: a new objective from the same line counts on,
    // unless the game's answer took the last objective out (it is on our line or ours: an answer
    // about the objective, not the front)
    let objective_answer = ledger.sent.get(&okey).is_some_and(|s| matches!(&s.state, SentState::Refused(c) if c == "objective_on_front" || c == "objective_held"));
    let e = ledger
        .arrow_draws
        .entry(p.group.clone())
        .or_insert_with(|| (base.to_string(), 0, sig));
    if e.2 != sig || (e.0 != base && objective_answer) {
        *e = (base.to_string(), 0, sig);
    }
    // the drawings ended beside a manned arrow (no hold was set): once no arrow holds a division
    // the front is a clear field and draws afresh
    if e.1 > 2 && manned == Manned::No && !ledger.arrow_held.contains_key(&p.group) {
        *e = (base.to_string(), 0, sig);
        records.push(json!({"kind": "arrow_hold_ended", "operation": p.op, "group": p.group, "hour": hour, "cause": base,
            "reason": "the arrow that held the group's divisions beside its empty drawings is gone: arrows are drawn again"}));
    }
    e.0 = base.to_string();
    match e.1 {
        0 => Some(base.to_string()),
        1 => Some(format!("{base}:redraw")),
        // THE FRONT IS NOT WITHOUT AN ARROW WHILE ONE HOLDS ITS DIVISIONS (a live Poland bed: the
        // re-plan's drawings came back empty beside the stalled arrow holding 15 divisions, the
        // hold was set, and when that arrow ended the front stood nine days without one): the
        // drawings stop, no hold; the attack stands as it is until that arrow goes
        2 if manned == Manned::Beside => {
            e.1 = 3;
            records.push(json!({"kind": "replan_drawings_ended", "operation": p.op, "group": p.group, "hour": hour, "cause": base,
                "reason": "the re-plan's arrow was drawn and redrawn and the game left it empty beside the arrow holding the divisions: that arrow attacks on; the front draws again once it goes"}));
            None
        }
        2 => {
            e.1 = 3;
            ledger.arrow_held.insert(p.group.clone(), sig);
            records.push(json!({"kind": "fault", "fault": "offensive_no_divisions", "code": "offensive_no_divisions", "operation": p.op,
                "group": p.group, "hour": hour, "cause": base, "front_provinces": front.len(),
                "reason": "the arrow was drawn on a clear field and redrawn once and the game handed it no arrow with divisions: no further arrow from this front, for any objective, until its line changes"}));
            None
        }
        _ => None,
    }
}

/// THE GROUP FRONT HOLDS, THE ATTACKING ARMIES ATTACK (four wars of the gate's Poland bed: the
/// operation's offensive and front went to an army group whose 34 of 60, 22 of 42 and 29 of 42
/// divisions stood on the borders the allocation keeps as cover; the armies were judged by the
/// enemy divisions seen across, the allocation by its screens): every army of a plan's group
/// whose divisions stand mostly in the allocation's cover states is one of the plan's covers, and
/// while the rest of the group still stands mostly there the armies with the most cover go to the
/// covers too, so the group order never carries a cover. `cover`: None = the allocation is not
/// read (UNKNOWN: every army counts as cover, no group order goes); Some(None) = no focus yet.
/// One row a day per group whose covers it names, with its inputs.
pub fn covers_by_allocation(
    gp: &mut GroupPlans,
    w: &World,
    cover: Option<Option<&BTreeSet<StateId>>>,
    ledger: &mut Ledger,
    hour: GameHour,
) -> Vec<Value> {
    let mut rows = Vec::new();
    let Some(cover) = cover else {
        for p in gp.plans.iter_mut() {
            let all: Vec<String> = p
                .armies
                .iter()
                .filter(|a| !p.covers.contains(a))
                .cloned()
                .collect();
            p.covers.extend(all);
            rows.push(json!({"kind": "group_covers", "operation": p.op, "group": p.group, "hour": hour, "cover_states": "UNKNOWN:allocation",
                "covers": p.covers, "reason": "the allocation is not read: which armies cover is UNKNOWN, no group order goes"}));
        }
        return rows;
    };
    let Some(cover) = cover else { return rows };
    let day = hour.div_euclid(DAY);
    for p in gp.plans.iter_mut() {
        // per army: (name, divisions in cover states, divisions)
        let mut per: Vec<(String, usize, usize)> = p
            .armies
            .iter()
            .filter_map(|n| w.army_index.get(n).map(|i| &w.armies[*i]))
            .filter(|a| !a.divs.is_empty())
            .map(|a| {
                (
                    a.name.clone(),
                    a.divs
                        .iter()
                        .filter(|d| w.divs[**d].state.is_some_and(|s| cover.contains(&s)))
                        .count(),
                    a.divs.len(),
                )
            })
            .collect();
        let before = p.covers.len();
        for (n, cv, t) in &per {
            if 2 * cv > *t && !p.covers.contains(n) {
                p.covers.push(n.clone());
            }
        }
        per.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let rest = |covers: &[String]| {
            per.iter()
                .filter(|x| !covers.contains(&x.0))
                .fold((0, 0), |s, x| (s.0 + x.1, s.1 + x.2))
        };
        for (n, cv, _) in &per {
            let (c, t) = rest(&p.covers);
            if 2 * c <= t {
                break;
            }
            if *cv > 0 && !p.covers.contains(n) {
                p.covers.push(n.clone());
            }
        }
        if p.covers.len() > before
            && ledger
                .gate
                .get(&format!("group_covers:{}", p.group))
                .is_none_or(|d| d.0 != day)
        {
            ledger
                .gate
                .insert(format!("group_covers:{}", p.group), (day, 0, 0));
            rows.push(json!({"kind": "group_covers", "operation": p.op, "group": p.group, "hour": hour, "cover_states": cover.len(),
                "armies": per.iter().map(|(n, c, t)| json!({"army": n, "in_cover": c, "divisions": t})).collect::<Vec<_>>(), "covers": p.covers,
                "reason": "armies standing mostly on the borders the allocation keeps as cover hold under the group front; the others attack by fronts and arrows of their own"}));
        }
    }
    rows
}

/// The simple plan's orders for this hour: the group front, the group offensive at the
/// objective, the execute; a group not executing for a game day is a fault (it is re-executed
/// at once whenever the lapse is seen).
pub fn simple_war(
    plans: &GroupPlans,
    w: &World,
    ledger: &mut Ledger,
    hour: GameHour,
) -> (Vec<Order>, Vec<Value>) {
    let mut orders = Vec::new();
    let mut records = Vec::new();
    let arm = closing_arm_owned(w, plans);
    for p in plans {
        let g = &p.group;
        let war = plans.read.get(g);
        // the objectives the operation's other groups go for (this group's go last)
        let others: BTreeSet<StateId> = plans
            .iter()
            .filter(|q| q.op == p.op && q.group != p.group)
            .filter_map(|q| q.objective)
            .collect();
        let gobj = format!("group:{g}");
        // the group's ROOT front: our group front read back (Verified), or a group front in the
        // read with no army of the group on a front of its own (a live bed: the group offensive
        // failed on a group that had only per-army fronts and no root yet)
        let root_read_back = ledger
            .sent
            .get(&format!("{gobj}|front"))
            .is_some_and(|s| s.state == SentState::Applied);
        let own_fronts = p
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .any(|a| a.orders.iter().any(|o| o.kind == "front"));
        // (a group front in the read after our own group front was sent is that root)
        let ours = ledger
            .sent
            .get(&format!("{gobj}|front"))
            .is_some_and(|s| !matches!(s.state, SentState::Refused(_)));
        // A ROOT THAT ATTACKS IS NEVER REDRAWN (a live war bed: the group's root executed its
        // offensive with 31 divisions from the declaring hour; on the second day an army with a
        // front of its own joined the group, our first front's answer had been judged unseen, so
        // the read no longer counted as our root and a new group front went: two new roots with
        // 16 divisions, no offensive and no execute for the rest of the war): a group front in
        // the read that executes or carries an offensive stands, whoever drew it
        let attacking_root = w
            .groups
            .iter()
            .filter(|x| &x.name == g)
            .flat_map(|x| x.orders.iter())
            .any(|o| {
                o.kind == "front"
                    && o.divisions > 0
                    && (o.executing || o.children.iter().any(|c| c.kind == "offensive"))
            });
        let front =
            root_read_back || attacking_root || (group_front(w, p) && (ours || !own_fronts));
        let off = group_offensive(w, p);
        let executing = group_executing(w, p);
        // AN OFFENSIVE OF THE GROUP INTO ANOTHER ENEMY IS REMOVED (two live beds: the group's
        // offensive went west while the declared enemy took our border states): one group order
        // per such offensive, read back by the armies read
        for o in w
            .groups
            .iter()
            .filter(|x| &x.name == g)
            .flat_map(|x| x.orders.iter())
            .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        {
            let other = o.kind == "offensive"
                && !o.states.is_empty()
                && o.states.iter().all(|s| {
                    w.states
                        .get(s)
                        .and_then(|x| x.owner.as_deref())
                        .is_some_and(|ow| !p.enemies.iter().any(|e| e == ow))
                });
            if !other {
                continue;
            }
            let key = format!("{gobj}|delete:{}", o.id);
            let cause = format!("{}:off_other_enemy:{}", p.op, o.id);
            if !ledger.may_send_after(&key, &cause, hour, SETTLE) {
                continue;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key,
                Sent {
                    hour,
                    cause: cause.clone(),
                    state: SentState::Pending,
                    order_id: id.clone(),
                },
            );
            records.push(json!({"kind": "battle_line", "operation": p.op, "hour": hour, "chosen": "hoi4_army_plan", "group_plan": true,
                "args": {"army": g, "delete_order": o.id}, "states": o.states,
                "reason": format!("{}: the group's offensive {} aims at {:?}, no state of {}: removed; the group attacks this operation's enemy", p.op, o.id, o.states, p.enemies.join(","))}));
            orders.push(Order {
                id,
                lane: LANE,
                tool: "hoi4_army_plan".into(),
                args: json!({"army": g, "delete_order": o.id}),
                objects: vec![format!("army_group:{g}")],
                cause,
                value: 3.5,
                expect: None,
                undoes: vec![],
            });
        }
        // one order under a ledger key `{obj}|{kind}` (obj `group:<g>` or `army:<a>`)
        #[allow(clippy::too_many_arguments)]
        let push = |ledger: &mut Ledger,
                    obj: &str,
                    kind: &str,
                    tool: &str,
                    args: Value,
                    cause: String,
                    value: f64,
                    settle: GameHour,
                    why: String|
         -> Option<(Order, Value)> {
            let key = format!("{obj}|{kind}");
            let changed = ledger.sent.get(&key).is_some_and(|s| s.cause != cause);
            if !changed && !ledger.may_send_after(&key, &cause, hour, settle) {
                return None;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key,
                Sent {
                    hour,
                    cause: cause.clone(),
                    state: SentState::Pending,
                    order_id: id.clone(),
                },
            );
            let rec = json!({"kind": "battle_line", "operation": p.op, "hour": hour, "chosen": tool, "args": args, "group_plan": true, "reason": why});
            let object = match obj.split_once(':') {
                Some(("group", n)) => format!("army_group:{n}"),
                _ => obj.to_string(),
            };
            Some((
                Order {
                    id,
                    lane: LANE,
                    tool: tool.into(),
                    args,
                    objects: vec![object],
                    cause,
                    value,
                    expect: None,
                    undoes: vec![],
                },
                rec,
            ))
        };
        let against: Value = if p.enemies.len() == 1 {
            json!(p.enemies[0])
        } else {
            json!(p.enemies)
        };
        let ahead_due = if p.ahead {
            execute_ahead_due(p, hour)
        } else {
            None
        };
        // a group root front already standing in the read on a group with a cover (drawn before the
        // split, or by another hand) is never redrawn by us: the group plan goes on over it (its
        // armies are the guard's), one fault row a day names the covers it holds
        let front = front
            || (!p.covers.is_empty()
                && group_front(w, p)
                && {
                    let day = hour.div_euclid(DAY);
                    if ledger
                        .gate
                        .get(&format!("covers_root:{g}"))
                        .is_none_or(|d| d.0 != day)
                    {
                        ledger.gate.insert(format!("covers_root:{g}"), (day, 0, 0));
                        records.push(json!({"kind": "fault", "fault": "group_root_holds_cover", "code": "group_root_holds_cover", "operation": p.op, "group": g,
                    "hour": hour, "covers": p.covers,
                    "reason": "a group root front stands on a group holding the cover of another border: never redrawn by us, it holds; the group takes no offensive or execute, its attacking armies attack by their own fronts"}));
                    }
                    true
                });
        // (with covers the group order is never the attack's, whether its root stands or not)
        if !front || !p.covers.is_empty() {
            // A GROUP FRONT TAKES EVERY ARMY OF THE GROUP: never posted while an army of the group
            // covers another border (a live war bed: the front drawn on the target's border took
            // the western cover with it); the structure splits the group first (one row a day)
            if !p.covers.is_empty() {
                let day = hour.div_euclid(DAY);
                // the hour the hold began (kept while the group stays mixed in the reads)
                let since = ledger
                    .gate
                    .entry(format!("covers_since:{g}"))
                    .or_insert((hour, 0, 0))
                    .0;
                let attackers: Vec<&super::world::Army> = p
                    .armies
                    .iter()
                    .filter(|a| !p.covers.contains(a))
                    .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                    .filter(|a| !a.divs.is_empty())
                    .collect();
                // THE SPLIT NOT SHOWN WITHIN ITS SETTLE (ordered and not read, refused, or not to
                // be had): the attackers attack by fronts of their own under the same operation,
                // the covers keep standing; the group front stays held
                let by_army = hour - since >= SETTLE;
                if ledger
                    .gate
                    .get(&format!("covers:{g}"))
                    .is_none_or(|d| d.0 != day)
                {
                    ledger.gate.insert(format!("covers:{g}"), (day, 0, 0));
                    records.push(json!({"kind": "group_front_held", "operation": p.op, "group": g, "hour": hour, "covers": p.covers, "since": since,
                        "attackers": attackers.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), "by_army_fronts": by_army,
                        "reason": if by_army { "the group holds armies covering another border and its split is not shown within a settle: its attacking armies attack by fronts of their own, the covers stand" }
                            else { "the group holds armies covering another border: a group front would take them off it; the group is split first" }}));
                }
                if by_army {
                    for a in attackers {
                        let aobj = format!("army:{}", a.name);
                        // (an order of this hold read back counts as the read showing it, as the
                        // group's root does)
                        let applied = |k: &str| {
                            ledger.sent.get(&format!("{aobj}|{k}")).is_some_and(|s| {
                                s.state == SentState::Applied && s.cause.contains(":held_group_")
                            })
                        };
                        if !a.orders.iter().any(|o| o.kind == "front") && !applied("front") {
                            let own: Vec<StateId> = a
                                .states
                                .keys()
                                .copied()
                                .filter(|s| p.border.contains(s))
                                .collect();
                            if own.is_empty() {
                                continue;
                            }
                            if let Some((o, r)) = push(ledger, &aobj, "front", "hoi4_army_front", json!({"army": a.name, "against": against, "own_states": own}),
                                format!("{}:held_group_front", p.op), 3.0, SETTLE,
                                format!("{}: {g} holds the cover of another border: {} draws its own front on the border it stands on", p.op, a.name)) {
                                orders.push(o);
                                records.push(r);
                            }
                        } else if !army_offensive(w, a)
                            && !applied("offensive")
                            && !a.orders.iter().any(unmanned_front)
                        {
                            let Some(obj) = p.objective else { continue };
                            if let Some((o, r)) = push(ledger, &aobj, "offensive", "hoi4_army_offensive", json!({"army": a.name, "state_id": obj}),
                                format!("{}:held_group_offensive", p.op), 3.0, SETTLE,
                                format!("{}: {g} holds the cover of another border: {} attacks the war's objective from its own front", p.op, a.name)) {
                                orders.push(o);
                                records.push(r);
                            }
                        } else if !a.executing && (!p.ahead || ahead_due.is_some()) {
                            let (cause, why) = match &ahead_due {
                                Some(why) => (format!("{}:held_group_execute_ahead", p.op), format!("{}: {g} holds the cover of another border: {} executes its own offensive ahead of the declaration: {why}", p.op, a.name)),
                                None => (format!("{}:held_group_execute", p.op), format!("{}: {g} holds the cover of another border: {} executes its own offensive", p.op, a.name)),
                            };
                            if let Some((o, r)) = push(
                                ledger,
                                &aobj,
                                "execute",
                                "hoi4_army_plan",
                                json!({"army": a.name, "execute": true}),
                                cause,
                                4.0,
                                EXECUTE_SETTLE,
                                why,
                            ) {
                                orders.push(o);
                                records.push(r);
                            }
                        }
                    }
                }
                continue;
            }
            ledger.gate.remove(&format!("covers_since:{g}"));
            if let Some((o, r)) = push(
                ledger,
                &gobj,
                "front",
                "hoi4_army_front",
                json!({"army": g, "against": against, "own_states": p.border.iter().take(64).collect::<Vec<_>>()}),
                format!("{}:group_front", p.op),
                3.0,
                SETTLE,
                format!(
                    "{}: one army-group front along the whole border with {} ({} own states)",
                    p.op,
                    p.enemies.join(","),
                    p.border.len()
                ),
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
        for o in w
            .groups
            .iter()
            .filter(|x| &x.name == g)
            .flat_map(|x| x.orders.iter())
            .filter(|o| o.kind == "front")
        {
            let k = format!("{g}|{}", o.id);
            let before = ledger.root_divs.insert(k.clone(), (o.divisions, hour));
            if let Some((n0, h0)) = before {
                if o.divisions < n0 {
                    let by: Vec<String> = ledger
                        .sent
                        .iter()
                        .filter(|(key, s)| {
                            s.hour >= h0
                                && p.armies.iter().any(|a| {
                                    key.starts_with(&format!("army:{a}|"))
                                        || key.contains(&format!("+{a}"))
                                })
                                && !key.ends_with("|execute")
                        })
                        .map(|(key, s)| format!("{key} ({})", s.order_id))
                        .collect();
                    let fault = if o.divisions == 0 {
                        "group_root_emptied"
                    } else {
                        "group_root_shrank"
                    };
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
        for a in p
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
        {
            if bare_off && a.executing && !army_offensive(w, a) {
                // whole game days bare, each counted once in the first read that shows it (never
                // by an hour multiple: a read may skip that hour)
                let since = *ledger.bare_since.entry(a.name.clone()).or_insert(hour);
                let days = (hour - since).div_euclid(DAY);
                let k = format!("bare:{}", a.name);
                if days >= 1 && ledger.gate.get(&k).is_none_or(|d| d.0 != days) {
                    ledger.gate.insert(k, (days, 0, 0));
                    bare.push((a.name.clone(), since));
                }
            } else {
                ledger.bare_since.remove(&a.name);
                ledger.gate.remove(&format!("bare:{}", a.name));
            }
        }
        if !bare.is_empty() {
            // once per group and game day, whatever the number of armies
            let f = ledger
                .form_fails
                .entry(format!("{gobj}|offensive"))
                .or_insert((0, String::new()));
            f.0 += 1;
            f.1 = "executing_without_offensive".into();
            records.push(json!({"kind": "fault", "fault": "executing_without_offensive", "code": "executing_without_offensive",
                "operation": p.op, "group": g, "armies": bare, "hour": hour,
                "reason": "armies execute fronts with no offensive for a game day: no ground is taken; counted once against the offensive's form"}));
        }
        // (the game's answer to the last offensive, read before the form's count takes it off)
        let off_refused: Option<(String, String)> = ledger
            .sent
            .get(&format!("{gobj}|offensive"))
            .and_then(|sv| {
                if let SentState::Refused(c) = &sv.state {
                    Some((c.clone(), sv.cause.clone()))
                } else {
                    None
                }
            });
        let (off_fails, off_code) = ledger.form_failures(&format!("{gobj}|offensive"));
        let (ex_fails, ex_code) = ledger.form_failures(&format!("{gobj}|execute"));
        let armies: Vec<&super::world::Army> = p
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .collect();
        // the group offensive stands when the read shows it OR its own read-back attached it (a
        // live bed: Verified with group_attached while the group's read lists no offensive; the
        // re-send answered inproc_channel): what the read-back shows attached is never re-sent
        // ... but only while the read may still lag the answer (a game day): later the read
        // decides (a live probe: both offensives ended at the capital's line on day 34, the war
        // not won, and the group stood executing with none for eleven days; an answer from weeks
        // before must not stand for an offensive the read no longer shows)
        let attached = p.objective.is_some_and(|obj| {
            ledger
                .sent
                .get(&format!("{gobj}|offensive"))
                .is_some_and(|s| {
                    s.state == SentState::Applied
                        && hour - s.hour < SETTLE
                        && s.cause.starts_with(&format!("{}:offensive:{obj}", p.op))
                })
        });
        let off = off.or_else(|| attached.then(|| p.objective.into_iter().collect()));
        // the per-army form exists only when no group can be formed, never beside a standing
        // group plan: a group offensive the game does not apply is a fault row, answered by the
        // group form again
        let _ = off_fails;
        let per_army_off = false;
        // the group's root fronts with divisions, and those the read shows without an offensive
        // once the group's offensive stands, with the armies standing on them
        let all_roots: Vec<&super::world::PlanOrder> = w
            .groups
            .iter()
            .filter(|x| &x.name == g)
            .flat_map(|x| x.orders.iter())
            .filter(|o| o.kind == "front" && o.divisions > 0)
            .collect();
        // A REAR ROOT IS NO ATTACKING FRONT: a root none of whose line states lies on the war
        // border (no state of the operation's border, none another controller holds, none an
        // enemy-held state touches) faces nobody: the game draws it no offensive, so it gets
        // none, no fault, and waits for nothing (not in root_held, the roots waiting, the
        // execute gate or the attack share); one row names it
        let rear: BTreeSet<i64> = all_roots
            .iter()
            .filter(|r| rear_root(w, p, r))
            .map(|r| r.id)
            .collect();
        for r in all_roots.iter().filter(|r| rear.contains(&r.id)) {
            if let std::collections::btree_map::Entry::Vacant(e) =
                ledger.root_answers.entry(format!("{g}|{}|rear", r.id))
            {
                e.insert((0, hour));
                records.push(json!({"kind": "rear_root", "operation": p.op, "group": g, "hour": hour, "root": r.id, "divisions": r.divisions, "states": r.states,
                    "reason": "none of this root's line states is on the war border: it faces no enemy, takes no offensive and holds the group's plan for nothing"}));
            }
        }
        let roots: Vec<&super::world::PlanOrder> = all_roots
            .into_iter()
            .filter(|r| !rear.contains(&r.id))
            .collect();
        // (an army with divisions on a root that attacks stays on the group's form: its own
        // front would take them off that attack; an army on two roots without one is taken once,
        // on the larger)
        // (the bridge draws the group's offensive from every root that holds divisions and
        // answers per root: a root is judged by a read taken after that answer, never by one
        // from before it)
        let answered = ledger
            .sent
            .get(&format!("{gobj}|offensive"))
            .is_none_or(|sv| sv.state != SentState::Pending && hour > sv.hour);
        // A ROOT IS ANSWERED BY THE GROUP'S OWN OFFENSIVE FIRST (a live probe: the bridge draws
        // from every root and answers per root; a root split off on day 8 stood bare; two small
        // roots answered no_order): a root the read shows holding divisions and no offensive
        // after an answer counts one answer against it; under two such answers the group
        // offensive is sent again (one call: the attached roots answer already_attached); after
        // two, that root goes down the per-army ladder. Never re-sent by the clock.
        let mut resend_roots: Vec<i64> = Vec::new();
        let mut ladder_roots: BTreeSet<i64> = BTreeSet::new();
        if !per_army_off && off.is_some() && answered {
            let sent_at = ledger
                .sent
                .get(&format!("{gobj}|offensive"))
                .map(|sv| sv.hour);
            for r in roots.iter().filter(|r| !root_covered(w, r)) {
                let e = ledger
                    .root_answers
                    .entry(format!("{g}|{}", r.id))
                    .or_insert((0, GameHour::MIN));
                if let Some(h) = sent_at.filter(|h| *h > e.1) {
                    e.0 += 1;
                    e.1 = h;
                }
                if e.0 >= 2 {
                    ladder_roots.insert(r.id);
                } else {
                    resend_roots.push(r.id);
                }
            }
        }
        // a root still bare after two answers stays a hold with a row (a small bare root cost a
        // probe nothing: 5 of 48 divisions, 43 attacking); the per-army ladder that drew the
        // armies on it their own fronts pulled whole armies off the attacking roots
        for r in roots.iter().filter(|r| ladder_roots.contains(&r.id)) {
            let k = format!("{g}|{}|held", r.id);
            if let std::collections::btree_map::Entry::Vacant(e) = ledger.root_answers.entry(k) {
                e.insert((0, hour));
                records.push(json!({"kind": "root_held", "operation": p.op, "group": g, "hour": hour, "root": r.id, "divisions": r.divisions,
                    "reason": "the group's offensive left this root without one after two answers: it holds; no army of the group leaves the group's front"}));
            }
        }
        // A FRONT THAT NO LONGER CARRIES ITS GROUP IS MANNED AGAIN (campaign game 5: Army Group 1's
        // front drawn once on war day 0 held 19 to 21 of the group's 75 divisions for 170 days; the
        // others were taken off it by moves and never came back): while the group's attacking roots
        // hold fewer divisions than the group has free (not in combat, no order of another hand
        // within a game day), the group's divisions are put over its fronts by the game's own
        // distribute (each front keeps the divisions by it, an offensive takes a front's new ones);
        // at most once a game day, never while a cover stands or a re-plan runs
        // (a division whose pocket task ended since the group's last distribute goes back the
        // hour it ended: a new cause, not the day's wait)
        let short = front_short(w, p, ledger, &roots, hour);
        let prev = ledger
            .sent
            .get(&format!("{gobj}|distribute"))
            .map(|s| (s.hour, s.cause.clone()));
        let last = prev.as_ref().map(|x| x.0);
        let released = released_since(w, p, ledger, last);
        // A CUT-OFF PART'S DIVISIONS ARE NOT THE GROUP'S TO SPREAD (4 of 4 war beds: a distribute
        // spread the exclave's 14 divisions of a grouped army over the main border in 9 days and
        // the exclave fell): while any division of the group stands on a cut-off part, no
        // distribute goes (they are detached into the part's holder first); a row once a day
        let cut_here: Vec<&str> = p
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .flat_map(|a| a.divs.iter().filter_map(|d| w.divs.get(*d)))
            .filter(|d| ledger.cut_off.contains(&d.id))
            .map(|d| d.id.as_str())
            .collect();
        if short.is_some()
            && !cut_here.is_empty()
            && ledger
                .root_answers
                .insert(
                    format!("{g}|cut_off_hold|{}", hour.div_euclid(24)),
                    (0, hour),
                )
                .is_none()
        {
            records.push(json!({"kind": "front_manning_held", "operation": p.op, "group": g, "hour": hour, "cut_off_divisions": cut_here.len(), "chosen": "hold",
                "reason": "divisions of the group stand on a part of our land cut off from the rest: a distribute would spread them away from it; they join the part's holder first"}));
        }
        if let Some((on, free, total)) = short.filter(|_| {
            p.covers.is_empty() && !ledger.replan.contains_key(g) && cut_here.is_empty()
        }) {
            let base = format!("{}:front_manned", p.op);
            // with no new release the cause stands (the day's wait holds), whichever form it had
            let cause = match released.iter().map(|(_, h)| *h).max() {
                Some(h) => format!("{base}:pocket_released:{h}"),
                None => prev
                    .map(|x| x.1)
                    .filter(|c| c.starts_with(&base))
                    .unwrap_or(base),
            };
            if let Some((o, r)) = push(ledger, &gobj, "distribute", "hoi4_army_plan", json!({"army": g, "distribute": true}), cause, 3.0, SETTLE,
                format!("{}: the group's fronts hold {on} of its {total} divisions while {free} stand free off them: put over its fronts again", p.op)) {
                records.push(json!({"kind": "front_manning", "operation": p.op, "group": g, "hour": hour, "on_front": on, "free_off_front": free, "group_divisions": total,
                    "pocket_released": released.iter().map(|(d, h)| json!([d, h])).collect::<Vec<_>>(), "last_distribute": last,
                    "roots": roots.iter().map(|r| json!([r.id, r.divisions])).collect::<Vec<_>>(),
                    "reason": "the group's front no longer carries its free divisions: the group's divisions go over its fronts again"}));
                orders.push(o);
                records.push(r);
            }
        }
        let fallback: Vec<(&super::world::PlanOrder, Vec<&super::world::Army>)> = Vec::new();
        // (an army's own front beside the group's is never touched by a per-army order: the emit
        // guard refuses every order on an army of a group whose plan stands; the group's front
        // and offensive carry its divisions)
        let _ = root_read_back;
        let after_ended = ledger.attack_day.contains_key(g);
        // an arrow the game left without divisions is removed when seen (a live bed's group front
        // carried 30 of them)
        if !ledger.replan.contains_key(g) {
            arrow_clear(w, ledger, p, hour, false, &mut orders, &mut records);
        }
        // the game's answer to our last offensive: objective_on_front / objective_held take that
        // state out for this group and the next candidate goes in the same hour (not a failure)
        if let Some((code, cause)) = &off_refused {
            {
                let game = code != control::NEVER_RAN
                    && code != control::JUDGED
                    && code != "unchanged_cause"
                    && !code.starts_with("undelivered:")
                    && !code.contains("channel")
                    && !code.contains("route")
                    && !crate::exec_rules::never_reached_game(code);
                let code = if code == "objective_on_front" || code == "objective_held" {
                    code.clone()
                } else if game && off.is_none() && !roots.is_empty() {
                    format!("no_way:{code}")
                } else {
                    String::new()
                };
                if !code.is_empty() {
                    if let Some(st) = cause.rsplit(':').find_map(|x| x.parse::<StateId>().ok()) {
                        if ledger
                            .objective_out
                            .entry(g.clone())
                            .or_default()
                            .insert(st, code.clone())
                            .is_none()
                        {
                            // (no_way: the game made no offensive from this front toward it, campaign
                            // game 5: a group stood 190 days on a one-province front, the same
                            // objective answered no_order four times and never sent again)
                            records.push(json!({"kind": "objective_out", "operation": p.op, "group": g, "hour": hour, "state": st, "answer": code,
                                "reason": "the game's answer took this objective out for the group: the next candidate this hour"}));
                        }
                    }
                }
            }
        }
        let line: BTreeSet<super::world::ProvId> = w
            .groups
            .iter()
            .filter(|x| &x.name == g)
            .flat_map(|x| x.orders.iter())
            .filter(|o| o.kind == "front")
            .flat_map(|o| o.provinces.iter().copied())
            .collect();
        // (while a re-plan is under way it owns the group's offensive: the objective path and the
        // re-plan sending in turn made each other's cause new and both went every hour on a bed)
        let replanning = ledger.replan.contains_key(g);
        // THE NEXT OBJECTIVE IS ORDERED BEFORE THE CURRENT FALLS: every live arrow's targets
        // about to fall (`arrow_falling`) and a next objective beyond them: chosen and drawn now
        // (the falling arrow is removed in the same pass, break before make)
        let falling: Vec<Value> = if off.is_some() && !replanning {
            let live: Vec<&super::world::PlanOrder> = group_arrows(w, g)
                .into_iter()
                .filter(|o| arrow_live(w, p, o))
                .collect();
            let f: Vec<Value> = live.iter().filter_map(|o| arrow_falling(w, p, o)).collect();
            if f.len() == live.len() {
                f
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let mut out_ahead = ledger.objective_out.get(g).cloned().unwrap_or_default();
        for st in falling
            .iter()
            .flat_map(|f| f["states"].as_array().cloned().unwrap_or_default())
        {
            if let Some(s) = st["state"].as_u64() {
                out_ahead.insert(s as StateId, "falling".into());
            }
        }
        let ahead = (!falling.is_empty())
            .then(|| next_objective(w, p, &line, Some(&out_ahead), &others))
            .flatten();
        if let Some((obj, why)) = &ahead {
            if ledger.group_objective.get(g) != Some(obj) {
                records.push(json!({"kind": "objective_ahead", "operation": p.op, "group": g, "hour": hour, "next": obj, "why": why, "falling": falling,
                    "reason": "the group's objective is about to fall (no enemy division in it, nothing left to take or our divisions in it): the next is ordered now"}));
            }
        }
        let off = if ahead.is_some() { None } else { off };
        let next = if ahead.is_some() {
            ahead
        } else if off.is_none() && !replanning {
            next_objective(w, p, &line, ledger.objective_out.get(g), &others)
        } else {
            None
        };
        if off.is_none() && !replanning {
            // A FRONT THE GAME FINDS NO WAY FROM GETS ANOTHER OBJECTIVE, THEN ANOTHER FRONT (campaign
            // game 5: Army Group 2's 25 divisions stood the whole war on a one-province front, its
            // offensive answered no_order "no way from this root's front to the objective" and the
            // same execute went again for 190 days, 3543 group_not_executing rows): after that
            // answer the enemy state facing the group's own front nearest the objective is its
            // objective (a way the game finds from that line); with none left the group's orders
            // are cleared once and its front drawn again on its border; after that a fault row a
            // day names the group for the structure (its armies to a group that can attack)
            let out = ledger.objective_out.get(g).cloned().unwrap_or_default();
            let no_way = out.values().any(|c| c.starts_with("no_way"));
            let facing = if no_way {
                facing_pick(w, p, &roots, &out)
            } else {
                None
            };
            let pick = facing
                .or(next.as_ref().map(|n| n.0))
                .or(p.objective.filter(|o| !no_way || !out.contains_key(o)));
            if pick.is_none() && no_way {
                let day = hour.div_euclid(DAY);
                if !ledger.gate.contains_key(&format!("front_redrawn:{g}")) {
                    ledger
                        .gate
                        .insert(format!("front_redrawn:{g}"), (hour, 0, 0));
                    if let Some(o) = ledger.objective_out.get_mut(g) {
                        o.retain(|_, c| !c.starts_with("no_way"));
                    }
                    if let Some((o, r)) = push(ledger, &gobj, "clear", "hoi4_army_plan", json!({"army": g, "clear_orders": true}), format!("{}:front_redraw", p.op), 3.5, SETTLE,
                        format!("{}: the game finds no way from the group's front to any enemy state it was given ({:?}): its orders are cleared and its front drawn again on its border", p.op, out.keys().collect::<Vec<_>>())) {
                        orders.push(o);
                        records.push(r);
                        records.push(json!({"kind": "group_front_redrawn", "operation": p.op, "group": g, "hour": hour, "out": out, "roots": roots.iter().map(|r| json!([r.id, r.divisions, r.states])).collect::<Vec<_>>(),
                            "reason": "no objective the game reaches from this front: the front is drawn again"}));
                    }
                } else if ledger
                    .gate
                    .get(&format!("no_way:{g}"))
                    .is_none_or(|d| d.0 != day)
                {
                    ledger.gate.insert(format!("no_way:{g}"), (day, 0, 0));
                    records.push(json!({"kind": "fault", "fault": "group_front_no_way", "code": "group_front_no_way", "operation": p.op, "group": g, "hour": hour,
                        "armies": p.armies, "out": out, "reason": "the group's front was drawn again and the game still finds no way to an enemy state: its armies belong to a group that can attack"}));
                }
                continue;
            }
            let Some(obj) = pick else {
                records.push(json!({"kind": "fault", "fault": "group_without_objective", "code": "group_without_objective", "operation": p.op,
                    "group": g, "hour": hour, "reason": "at war with a group front and no enemy state to attack"}));
                continue;
            };
            // an offensive answered applied a game day ago and still not in the read did not
            // attach: a fault row each time it goes again (once a game day at most)
            if let Some(sv) = ledger.sent.get(&format!("{gobj}|offensive")).filter(|sv| {
                sv.state == SentState::Applied
                    && hour - sv.hour >= SETTLE
                    && sv.cause == format!("{}:offensive:{obj}", p.op)
            }) {
                records.push(json!({"kind": "fault", "fault": "group_offensive_not_attached", "code": "group_offensive_not_attached", "operation": p.op,
                    "group": g, "hour": hour, "objective": obj, "sent": sv.hour, "order_id": sv.order_id,
                    "reason": "the group's offensive was answered applied a game day ago and the armies read shows none: sent again"}));
            }
            if !per_army_off {
                let base = format!("{}:offensive:{obj}", p.op);
                let cause = if arrow_clear(w, ledger, p, hour, true, &mut orders, &mut records) {
                    arrow_cause(
                        ledger,
                        p,
                        hour,
                        &base,
                        &line,
                        if group_arrows(w, g).iter().any(|a| a.divisions > 0) {
                            Manned::Drawn
                        } else {
                            Manned::No
                        },
                        &mut records,
                    )
                } else {
                    None
                };
                if let Some((o, mut r)) = cause.and_then(|cause| push(
                    ledger,
                    &gobj,
                    "offensive",
                    "hoi4_army_offensive",
                    group_line(p, obj),
                    cause,
                    3.0,
                    SETTLE,
                    format!("{}: one army-group offensive at state {obj} ({}; {})", p.op,
                        if facing.is_some() { "the enemy state facing the group's front nearest the objective: the game found no way from it to the last".to_string() }
                            else { next.as_ref().map_or("the objective that ends the war".to_string(), |n| n.1.clone()) },
                        if after_ended { "the group's offensives ended and the war is not won: the next objective" } else { "the first" }),
                )) {
                    // what the "no live offensive" judgement read: each arrow, its target
                    // states' owner and controller, and the operation's enemies
                    r["arrows_read"] = arrows_read(w, p);
                    r["enemies"] = json!(p.enemies);
                    orders.push(o);
                    records.push(r);
                    ledger.arrow_draws.entry(g.clone()).or_default().1 += 1;
                }
                ledger.group_objective.insert(g.clone(), obj);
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
                        let own: Vec<StateId> = a
                            .states
                            .keys()
                            .copied()
                            .filter(|s| p.border.contains(s))
                            .collect();
                        let own: Vec<StateId> = if own.is_empty() {
                            p.border.iter().copied().take(64).collect()
                        } else {
                            own
                        };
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
        // EVERY ROOT FRONT OF THE GROUP THAT HOLDS DIVISIONS CARRIES AN OFFENSIVE (a live probe:
        // the group form verified, four root fronts executing with 3, 30, 13 and 2 divisions and
        // the only offensive on the root of 13; 35 of 48 divisions held a front while 13
        // attacked; our attacks were 1 to 2 a day): the group's offensive is one call (the
        // bridge answers per root); a root the read shows without an offensive goes down the
        // ladder: the armies standing on it take offensives of their own (their own front
        // first), into the enemy states facing that root, the one nearest the war's objective
        // first; a state the game refuses is replaced by the next
        let mut roots_waiting: Vec<i64> = Vec::new();
        for (r, on_root) in &fallback {
            let forms = root_forms(w, r, &p.enemies, p.objective);
            if forms.is_empty() {
                continue;
            }
            let mut waiting = false;
            for a in on_root {
                if army_offensive(w, a) {
                    continue;
                }
                let aobj = format!("army:{}", a.name);
                if !a.orders.iter().any(|o| o.kind == "front") {
                    let own: Vec<StateId> = a
                        .states
                        .keys()
                        .copied()
                        .filter(|s| p.border.contains(s) || r.states.contains(s))
                        .collect();
                    let own: Vec<StateId> = if own.is_empty() {
                        r.states.iter().copied().filter(|s| w.is_own(*s)).collect()
                    } else {
                        own
                    };
                    if own.is_empty() {
                        continue;
                    }
                    waiting = true;
                    if let Some((o, rec)) = push(ledger, &aobj, "front", "hoi4_army_front", json!({"army": a.name, "against": against, "own_states": own}),
                        format!("{}:root_front:{}", p.op, r.id), 3.0, SETTLE,
                        format!("{}: the group's offensive left root front {} ({} divisions) without one: {} takes its own front there, then its offensive", p.op, r.id, r.divisions, a.name)) {
                        orders.push(o);
                        records.push(rec);
                    }
                    continue;
                }
                for (name, args, _) in &forms {
                    let kind = format!("offensive:root{}:{name}", r.id);
                    let (fails, code) = ledger.form_failures(&format!("{aobj}|{kind}"));
                    if fails >= 2 {
                        let e = ledger
                            .root_off
                            .entry(format!("{}|{name}", a.name))
                            .or_default();
                        if e.1 == 0 {
                            e.1 = 1;
                            records.push(json!({"kind": "fault", "fault": "order_form_replaced", "code": code, "operation": p.op, "group": g,
                                "hour": hour, "root": r.id, "army": a.name, "form_failed": name, "failures": fails,
                                "reason": format!("{}'s offensive {name} on root front {} came back not applied ({code}): the next state toward the objective", a.name, r.id)}));
                        }
                        continue;
                    }
                    let mut args = args.clone();
                    args["army"] = json!(a.name);
                    waiting = true;
                    if let Some((o, rec)) = push(ledger, &aobj, &kind, "hoi4_army_offensive", args,
                        format!("{}:root_off:{}:{name}", p.op, r.id), 3.0, SETTLE,
                        format!("{}: root front {} holds {} divisions and no offensive after the group's: {} attacks {name} from it", p.op, r.id, r.divisions, a.name)) {
                        orders.push(o);
                        records.push(rec);
                    }
                    break;
                }
            }
            if waiting {
                roots_waiting.push(r.id);
            }
        }
        // PREPARED AHEAD OF THE DECLARATION: the front and offensive stand, the planning builds;
        // the plan executes when the war begins (one row a game day)
        if p.ahead {
            let day = hour.div_euclid(DAY);
            // READY AT THE DECLARATION HOUR: from the plan's date less an execute's read-back, the
            // standing front and offensive execute (the group's own execute; the declaration rule
            // reads the target prepared once it applies)
            let off_led = ledger
                .sent
                .get(&format!("{gobj}|offensive"))
                .is_some_and(|s| s.state == SentState::Applied);
            if let Some(why) = &ahead_due {
                if !executing && (off.is_some() || off_led) {
                    let planning = planning_of(&armies);
                    if let Some((o, r)) = push(
                        ledger,
                        &gobj,
                        "execute",
                        "hoi4_army_plan",
                        json!({"army": g, "execute": true}),
                        format!("{}:execute_ahead", p.op),
                        4.0,
                        EXECUTE_SETTLE,
                        format!("{}: {why}", p.op),
                    ) {
                        let e = p.execute_ahead.as_ref();
                        records.push(json!({"kind": "execute_ahead", "operation": p.op, "group": g, "hour": hour, "declare_at": e.and_then(|e| e.declare_at),
                            "planning": planning, "planning_cap": e.map(|e| e.planning_cap),
                            "planning_days_short": match (planning, e) { (Some(x), Some(e)) if e.planning_gain > 0.0 => json!(((e.planning_cap - x).max(0.0) / e.planning_gain * 10.0).round() / 10.0), _ => Value::Null },
                            "reason": why}));
                        orders.push(o);
                        records.push(r);
                    }
                }
            }
            if ledger
                .gate
                .get(&format!("ahead:{g}"))
                .is_none_or(|d| d.0 != day)
            {
                ledger.gate.insert(format!("ahead:{g}"), (day, 0, 0));
                let planning = planning_of(&armies);
                records.push(json!({"kind": "prepared_ahead", "operation": p.op, "group": g, "hour": hour, "front": front, "offensive": off,
                    "planning": planning, "enemies": p.enemies,
                    "reason": "prepared ahead of the plan's dated declaration: the group fronted with its offensive; it executes when the war begins"}));
            }
            continue;
        }
        // THE ATTACK AS THE READ SHOWS IT, one row a game day: the share of the group's divisions
        // on a front that carries an offensive, the battles they attack in, the enemy's surrender
        // progress a day and the days to its capitulation at that pace against the deadline
        let stalled = attack_read(p, w, ledger, hour, &roots, &armies, executing, &mut records);
        // A STALLED ATTACK IS RE-PLANNED, never left (live beds: one offensive at a far state read
        // 0 of 1 for 60 days while three of five roots held no offensive; one objective kept for 27
        // days at a pace that missed the deadline): the first re-plan is the broad line across the
        // enemy states facing every root (every root takes it), the next the next objective with
        // the stalled ones taken out; the new offensive goes first, the stalled ones are removed
        // once it is applied
        // A RE-PLAN MUST BE WORTH ITS PLANNING LOSS (campaign game 5: 18 re-plans in one war, 16
        // successors without a division, the planning at 0.012-0.026 the whole war because each
        // drawing starts it again): a stall whose cause is not the arrow (the front short of the
        // group's divisions: manned above; the border's supply under the operation's line) keeps
        // the arrow; a new arrow goes only when the odds with its planning gone still clear the
        // attack line; after a successor that stood without divisions, never on odds not read.
        // One row a stall, judged again a game day later.
        // A SHORT PACE IS ANSWERED WITH FORCE BEFORE THE OBJECTIVE IS REDRAWN (four war beds: 18
        // re-plans, 9 successors with no division, planning never above 0.157 and the group's
        // objective changed 3-7 times a war, while most of the group stood off its offensive):
        // on the day the pace read is short the divisions the group holds off its offensive are
        // put onto the objective's arrow (the plan bar's assign); the objective is redrawn (a
        // re-plan here, the recovery's objective out) only when the read says more force cannot
        // reach it. One `stall_force` row a pace day carries the inputs.
        let pace = records
            .iter()
            .rev()
            .take_while(|r| r["hour"] == json!(hour))
            .find(|r| r["fault"] == "pace_short" && r["group"] == json!(g))
            .map(|r| {
                (
                    r["days_to_capitulation"].as_f64(),
                    r["days_to_deadline"].as_f64(),
                    r["share_on_offensive"].clone(),
                )
            });
        let force = pace.as_ref().filter(|_| executing && !ledger.replan.contains_key(g)).map(|(c, l, share)| {
            let mut f = force_read(w, p, ledger, hour, war, *c, *l, None, &arm);
            let send = f.sent();
            // the same divisions onto the same arrow go once: refused, or still off the offensive
            // a pace day after the game took them, the assign cannot bring the force (the read
            // decides, never a second identical order)
            let cause = f.arrow.map(|(arrow, _)| format!("{}:stall_force:{arrow}:{:016x}", p.op, control::fxhash(&send.join(","))));
            let prior = cause.as_ref().and_then(|c| ledger.sent.get(&format!("{gobj}|assign")).filter(|s| &s.cause == c).cloned());
            if f.cannot.is_none() {
                match &prior {
                    Some(s) if matches!(s.state, SentState::Refused(_)) => f.cannot = Some("assign_refused"),
                    Some(s) if hour - s.hour >= DAY => f.cannot = Some("assign_no_effect"),
                    _ => {}
                }
            }
            let mut chosen = if f.redraw_allowed() { "redraw_allowed" } else if f.cannot.is_some() { "held" } else if prior.is_some() { "assign_standing" } else { "assign" };
            if chosen == "assign" {
                let (arrow, _) = f.arrow.expect("an arrow when force can go");
                let cause = cause.clone().unwrap_or_default();
                match push(ledger, &gobj, "assign", "hoi4_army_plan", json!({"army": g, "assign": {"order": arrow, "divisions": send}}), cause, 4.0, SETTLE,
                    format!("{}: the pace is short: {} divisions off the offensive go onto arrow {arrow}", p.op, send.len())) {
                    Some((o, r)) => {
                        orders.push(o);
                        records.push(r);
                    }
                    None => chosen = "assign_standing",
                }
            }
            ledger.gate.insert(format!("stall_force:{g}"), (hour, u32::from(f.redraw_allowed()), send.len()));
            records.push(json!({"kind": "stall_force", "operation": p.op, "group": g, "hour": hour, "chosen": chosen, "stalled": stalled,
                "arrow": f.arrow.map(|a| a.0), "arrow_divisions": f.arrow.map(|a| a.1), "objective": ledger.group_objective.get(g).copied().or(p.objective),
                "days_to_capitulation": c, "days_to_deadline": l, "share_on_offensive": share,
                "supply": war.map_or(json!("UNKNOWN: no war read"), |r| r.supply.map_or(json!("UNKNOWN"), |s| json!(s))), "min_supply": war.map(|r| r.min_supply),
                "odds": war.and_then(|r| r.odds.map(|o| o.0.p)), "attack_line": war.map(|r| r.attack_line), "planning": planning_of(&armies),
                "pool": f.pool.len(), "pool_by_root": f.pool.iter().fold(BTreeMap::<String, u32>::new(), |mut m, (_, r)| { *m.entry(r.map_or("none".into(), |x| x.to_string())).or_default() += 1; m }),
                "want": f.want, "sent": send.len(), "cannot": f.cannot, "arm_owns": f.arm_owns,
                "reason": match chosen {
                    "assign" | "assign_standing" => "the pace is short and the group holds divisions off its offensive: they go onto the objective's arrow; the objective stands",
                    "redraw_allowed" => "the read says more force cannot reach the objective (no arrow, supply under the line, no division left off the offensive, or the assign refused or without effect a pace day later): a redraw may go",
                    _ => "the supply is not read: no force goes and no redraw either until it is",
                }}));
            f
        });
        let declined = (stalled && executing && !ledger.replan.contains_key(g))
            .then(|| match force.as_ref().filter(|f| !f.redraw_allowed()) {
                Some(f) => Some(("force_first", format!("the force read holds the objective ({}): more force goes before any redraw", f.cannot.unwrap_or("divisions sent")))),
                None => replan_declined(war, short.is_some(), ledger.gate.contains_key(&format!("replan_unmanned:{g}"))),
            })
            .flatten();
        if let Some((cause, why)) = &declined {
            let n = ledger.replanned.get(g).map_or(0, |x| x.1);
            ledger.replanned.insert(g.clone(), (hour, n));
            records.push(json!({"kind": "replan_declined", "operation": p.op, "group": g, "hour": hour, "cause": cause,
                "odds_now": war.and_then(|r| r.odds_now_and_redrawn()).map(|x| x.0), "odds_redrawn": war.and_then(|r| r.odds_now_and_redrawn()).map(|x| x.1),
                "planning": war.and_then(|r| r.odds.map(|o| o.1)), "attack_line": war.map(|r| r.attack_line), "supply": war.and_then(|r| r.supply),
                "planning_read": planning_of(&armies), "reason": why}));
        }
        if stalled && executing && declined.is_none() && !ledger.replan.contains_key(g) {
            let theirs = |s: &StateId| {
                w.states
                    .get(s)
                    .and_then(|x| x.owner.as_deref())
                    .is_some_and(|o| p.enemies.iter().any(|e| e == o))
            };
            let olds: Vec<&super::world::PlanOrder> = w
                .groups
                .iter()
                .filter(|x| &x.name == g)
                .flat_map(|x| x.orders.iter())
                .flat_map(|o| o.children.iter())
                .filter(|o| o.kind == "offensive" && o.states.iter().any(theirs))
                .collect();
            let n = ledger.replanned.get(g).map_or(0, |x| x.1) + 1;
            ledger.replan.insert(
                g.clone(),
                control::Replan {
                    hour,
                    n,
                    stalled: olds.iter().map(|o| o.id).collect(),
                    stalled_states: olds.iter().flat_map(|o| o.states.iter().copied()).collect(),
                },
            );
        }
        if let Some(rp) = ledger.replan.get(g).cloned() {
            let okey = format!("{gobj}|offensive");
            let posted = ledger
                .sent
                .get(&okey)
                .filter(|sv| sv.cause.starts_with(&format!("{}:replan{}:", p.op, rp.n)));
            // THE SUCCESSOR STANDS WHEN THE READ SHOWS IT, whatever the answer said (a live
            // campaign: 629 re-planned group arrows answered Diverged, each the game's new arrow
            // with no division beside the stalled one holding the front's 62; the answer was
            // taken as a refusal, the empty successor cleared and drawn again every few hours for
            // 230 days, and the stalled arrow never went): a live arrow that was not among the
            // stalled ones is the re-plan's drawing, and the stalled ones go so it takes their
            // divisions. Only an answer still pending waits.
            let stands = group_arrows(w, g)
                .iter()
                .any(|o| !rp.stalled.contains(&o.id) && arrow_live(w, p, o));
            let state = match posted.map(|sv| sv.state.clone()) {
                Some(SentState::Pending) => Some(SentState::Pending),
                _ if stands => Some(SentState::Applied),
                s => s,
            };
            match state {
                Some(SentState::Applied) => {
                    // the stalled offensives go once their successor stands in the read (the game
                    // hands a new arrow the divisions only when the arrow holding them goes: a live
                    // Poland bed's new arrow read 0 beside the manned one and 39 once it went), one
                    // a pass; then the re-plan is complete. A successor the read never shows within
                    // a game day: the attack stands as it is, the stalled arrows keep their divisions
                    let since = posted.map_or(hour, |sv| sv.hour);
                    // A SUCCESSOR IS NEVER LEFT EMPTY (four war beds: 9 of 18 successors read 0
                    // divisions at their first read): the stalled arrows' divisions and those the
                    // group holds off every offensive are put onto it as soon as it stands, before
                    // the stalled ones go
                    let succ = group_arrows(w, g)
                        .into_iter()
                        .find(|o| {
                            !rp.stalled.contains(&o.id) && arrow_live(w, p, o) && o.divisions == 0
                        })
                        .map(|o| o.id);
                    if let Some(sid) = succ {
                        let mut ids: Vec<String> = group_arrows(w, g)
                            .iter()
                            .filter(|o| rp.stalled.contains(&o.id))
                            .flat_map(|o| o.division_ids.iter().cloned())
                            .collect();
                        let f = force_read(w, p, ledger, hour, war, None, None, Some(sid), &arm);
                        ids.extend(f.pool.iter().map(|x| x.0.clone()));
                        ids.sort();
                        ids.dedup();
                        ids.truncate(512);
                        if !ids.is_empty() {
                            if let Some((o, r)) = push(ledger, &gobj, "assign", "hoi4_army_plan", json!({"army": g, "assign": {"order": sid, "divisions": ids}}),
                                format!("{}:replan{}:man:{sid}", p.op, rp.n), 4.0, SETTLE,
                                format!("{}: the re-planned arrow {sid} stands with no division: the stalled arrows' and the free divisions go onto it", p.op)) {
                                records.push(json!({"kind": "successor_manned", "operation": p.op, "group": g, "hour": hour, "replan": rp.n, "successor": sid,
                                    "divisions": o.args["assign"]["divisions"].as_array().map_or(0, Vec::len), "stalled": rp.stalled, "pool": f.pool.len(),
                                    "reason": "a re-planned arrow is never left empty: the divisions go onto it before the stalled arrows are removed"}));
                                orders.push(o);
                                records.push(r);
                            }
                        }
                    }
                    let next_del = rp
                        .stalled
                        .iter()
                        .find(|id| !ledger.sent.contains_key(&format!("{gobj}|delete:{id}")));
                    match next_del {
                        Some(_) if !stands && hour - since < SETTLE => {}
                        Some(_) if !stands => {
                            ledger.replan.remove(g);
                            ledger.replanned.insert(g.clone(), (hour, rp.n));
                            records.push(json!({"kind": "replan_done", "operation": p.op, "group": g, "hour": hour, "replan": rp.n, "stalled": rp.stalled,
                                "arrows_read": arrows_read(w, p),
                                "reason": "the re-planned offensive was answered but the read shows no new arrow a game day later: the stalled arrows keep their divisions and the attack stands as it is"}));
                        }
                        Some(id) => {
                            let key = format!("{gobj}|delete:{id}");
                            let cause = format!("{}:replan{}:remove:{id}", p.op, rp.n);
                            let oid = format!("u:{hour}:{:016x}", control::fxhash(&key));
                            ledger.sent.insert(
                                key,
                                Sent {
                                    hour,
                                    cause: cause.clone(),
                                    state: SentState::Pending,
                                    order_id: oid.clone(),
                                },
                            );
                            records.push(json!({"kind": "battle_line", "operation": p.op, "hour": hour, "chosen": "hoi4_army_plan", "group_plan": true,
                                "args": {"army": g, "delete_order": id}, "reason": format!("{}: the stalled offensive {id} is removed; the re-planned one stands", p.op)}));
                            orders.push(Order {
                                id: oid,
                                lane: LANE,
                                tool: "hoi4_army_plan".into(),
                                args: json!({"army": g, "delete_order": id}),
                                objects: vec![format!("army_group:{g}")],
                                cause,
                                value: 3.5,
                                expect: None,
                                undoes: vec![],
                            });
                        }
                        None => {
                            // the stalled ones are gone: the re-plan ends once the successor holds
                            // divisions in the read, or a game day after the last removal (the read
                            // of the hand-over lags the removal; an empty successor cleared at once
                            // would undo the re-plan)
                            let manned = group_arrows(w, g).iter().any(|o| {
                                !rp.stalled.contains(&o.id)
                                    && arrow_live(w, p, o)
                                    && o.divisions > 0
                            });
                            let last = rp
                                .stalled
                                .iter()
                                .filter_map(|id| {
                                    ledger
                                        .sent
                                        .get(&format!("{gobj}|delete:{id}"))
                                        .map(|s| s.hour)
                                })
                                .max()
                                .unwrap_or(rp.hour);
                            if manned || hour - last >= SETTLE {
                                ledger.replan.remove(g);
                                ledger.replanned.insert(g.clone(), (hour, rp.n));
                                if manned {
                                    ledger.gate.remove(&format!("replan_unmanned:{g}"));
                                } else {
                                    ledger
                                        .gate
                                        .insert(format!("replan_unmanned:{g}"), (hour, rp.n, 0));
                                    // A RE-PLAN NEVER LEAVES THE GROUP WITHOUT A MANNED OFFENSIVE (a
                                    // campaign game: the manned arrow went, its successor still read 0 a
                                    // day later, and the group stood three days with no offensive): the
                                    // group's front is drawn again as a first drawing (the path that
                                    // mans the arrow on war day 0), the empty successor cleared in the
                                    // same pass; the drawing stop of the front starts afresh
                                    ledger.arrow_held.remove(g);
                                    ledger.arrow_draws.remove(g);
                                    records.push(json!({"kind": "group_offensive_recovery", "operation": p.op, "group": g, "hour": hour, "replan": rp.n,
                                        "reason": "the re-planned arrow holds no division a game day after the stalled ones went: the group's offensive is drawn again as a first drawing"}));
                                }
                                records.push(json!({"kind": "replan_done", "operation": p.op, "group": g, "hour": hour, "replan": rp.n, "successor_manned": manned,
                                    "arrows_read": arrows_read(w, p),
                                    "reason": if manned { "the re-planned offensive stands with the divisions and the stalled ones are removed: the next stall is judged on a day after this" }
                                        else { "the stalled ones are removed and the re-planned offensive still holds no division a game day later: the group's own drawing takes over" }}));
                            }
                        }
                    }
                }
                Some(SentState::Pending) => {}
                _ => {
                    // the new offensive: the broad line on an odd re-plan, the next objective on an even one
                    let refused = posted
                        .filter(|sv| matches!(sv.state, SentState::Refused(_)))
                        .map(|sv| sv.cause.trim_end_matches(":redraw").ends_with(":line"));
                    if refused == Some(false) {
                        // the next objective refused too: the attack stands as it is until the next stall
                        ledger.replan.remove(g);
                        ledger.replanned.insert(g.clone(), (hour, rp.n));
                        records.push(json!({"kind": "replan_done", "operation": p.op, "group": g, "hour": hour, "replan": rp.n,
                            "reason": "the re-planned offensive was refused: the attack stands as it is until the next stall"}));
                        continue;
                    }
                    let broad = rp.n % 2 == 1 && refused.is_none();
                    let form: Option<(String, Value, String)> = if broad {
                        let mut facing: Vec<StateId> = Vec::new();
                        for r in &roots {
                            for (_, _, st) in root_forms(w, r, &p.enemies, p.objective) {
                                for x in st {
                                    if !facing.contains(&x) {
                                        facing.push(x);
                                    }
                                }
                            }
                        }
                        // (ONE objective: a group's offensive with a states list is refused
                        // army_group_not_army, and the same cause was refused again every hour
                        // after; the facing state of most points still to take, not a stalled one)
                        let us = w.player.as_deref();
                        let vp = |s: &StateId| w.states.get(s).map_or(0.0, |x| x.vp_to_take(us));
                        let pick = facing
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| !rp.stalled_states.contains(s))
                            .max_by(|a, b| vp(a.1).total_cmp(&vp(b.1)).then(b.0.cmp(&a.0)))
                            .or_else(|| facing.iter().enumerate().next())
                            .map(|(_, s)| *s);
                        pick.map(|f| {
                            ("line".to_string(), group_line(p, f), format!("the nearest line: state {f} of the {} enemy states facing the group's roots {facing:?}", facing.len()))
                        })
                    } else {
                        let out = ledger.objective_out.entry(g.clone()).or_default();
                        for s in &rp.stalled_states {
                            out.entry(*s).or_insert_with(|| "stalled".into());
                        }
                        next_objective(w, p, &line, ledger.objective_out.get(g), &others)
                            .map(|(obj, why)| (format!("{obj}"), group_line(p, obj), why))
                    };
                    match form {
                        Some((name, args, why)) => {
                            // (the empty and finished arrows go first; the stalled manned ones
                            // stay until the new one stands: the Applied arm above)
                            let base = format!("{}:replan{}:{name}", p.op, rp.n);
                            if arrow_clear(w, ledger, p, hour, true, &mut orders, &mut records) {
                                // THE STALLED ARROWS STAY UNTIL THEIR SUCCESSOR STANDS (the audited
                                // Poland bed: the stalled one removed ahead of its successor left the
                                // attacking group without an executing arrow 4 game days; a campaign
                                // record removed nine stalled arrows that way in one month): the
                                // Applied arm removes them once the successor is read, and a successor
                                // still empty a game day after is drawn again as a first drawing
                                // (manned = an arrow drawn since the stall holds divisions; the
                                // stalled ones always do, and counting them restarted the drawing
                                // count on every re-plan: 496 arrows from one front in a campaign)
                                let manned = if group_arrows(w, g)
                                    .iter()
                                    .any(|a| a.divisions > 0 && !rp.stalled.contains(&a.id))
                                {
                                    Manned::Drawn
                                } else if group_arrows(w, g).iter().any(|a| {
                                    a.divisions > 0
                                        && arrow_live(w, p, a)
                                        && ledger
                                            .sent
                                            .get(&format!("{gobj}|delete:{}", a.id))
                                            .is_none_or(|d| d.hour < hour)
                                }) {
                                    // (one removed in this pass is gone for the drawing)
                                    Manned::Beside
                                } else {
                                    Manned::No
                                };
                                match arrow_cause(ledger, p, hour, &base, &line, manned, &mut records) {
                                    Some(cause) => {
                                        if let Some((o, r)) = push(ledger, &gobj, "offensive", "hoi4_army_offensive", args, cause, 3.0, SETTLE,
                                            format!("{}: the attack stalled (re-plan {}): {why}; the stalled offensives {:?} go once it stands", p.op, rp.n, rp.stalled)) {
                                            orders.push(o);
                                            records.push(r);
                                            ledger.arrow_draws.entry(g.clone()).or_default().1 += 1;
                                        }
                                    }
                                    None => {
                                        ledger.replan.remove(g);
                                        ledger.replanned.insert(g.clone(), (hour, rp.n));
                                    }
                                }
                            }
                        }
                        None => {
                            // nothing to re-plan to: the attack stands as it is
                            ledger.replan.remove(g);
                            ledger.replanned.insert(g.clone(), (hour, rp.n));
                        }
                    }
                }
            }
        }
        let begun_key = format!("attack_begun:{}:{g}", p.op);
        if executing {
            ledger.idle_since.remove(g);
            ledger.gate.remove(g);
            ledger.gate.entry(begun_key).or_insert((hour, 0, 0));
            continue;
        }
        // NO EXECUTE GATE AT WAR (a live war bed: the first execute came 2 days and the main
        // group's 5 days after the declaration while divisions were counted onto the line; the
        // planning bonus is spent by the attack anyway): the war is read, the offensive stands,
        // the plan executes in the same pass; divisions still arriving join the executing front
        let _ = &roots_waiting;
        // ... BUT ONLY AN ATTACK ITS OPERATION STANDS BEHIND (campaign game 5: a group's
        // offensive into the second enemy executed while that war's operation still waited in
        // Prepare, and the losses ran 70 000 own to 54 000 theirs): a group under an operation in
        // Prepare executes only when the odds on its border already clear the operation's attack
        // line; a computed operation's group (no plan row behind it) executes only where they
        // clear it (odds not read: the operation's own phase decides). The front and offensive
        // stand meanwhile and build their planning; one row a game day names the hold.
        // AN ATTACK UNDER WAY IS NOT HELD AGAIN (three war beds: every hold came after the group's
        // first execute of the war, on the successor a re-plan drew; 54-69 divisions stood 5 to 8
        // days, and a 15-21 division group 17 days, at odds under the line while the re-plan rule
        // had already weighed the planning it gave up): the computed hold opens an attack, it does
        // not stop one; the operation's Prepare hold stays.
        let begun = ledger.gate.contains_key(&begun_key);
        if let Some(why) = war.and_then(|r| execute_held(r, begun)) {
            let day = hour.div_euclid(DAY);
            if ledger
                .gate
                .get(&format!("exec_held:{g}"))
                .is_none_or(|d| d.0 != day)
            {
                ledger.gate.insert(format!("exec_held:{g}"), (day, 0, 0));
                let r = war.expect("held by a read");
                records.push(json!({"kind": "execute_held", "operation": p.op, "group": g, "hour": hour, "prepare": r.prepare, "computed": r.computed,
                    "odds": r.odds.map(|o| o.0.p), "planning": r.odds.map(|o| o.1), "attack_line": r.attack_line, "offensive": off.is_some(), "reason": why}));
            }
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
        let ready: Vec<&&super::world::Army> = armies
            .iter()
            .filter(|a| !a.executing && (off.is_some() || army_offensive(w, a)))
            .collect();
        // the execute is the group's own, always: a per-army execute names an army of the group
        // (refused at the emit); a lapse is the group execute again with the fault row
        let _ = ex_fails;
        let per_army_ex = per_army_off;
        let mut sent = Vec::new();
        if !per_army_ex {
            if off.is_some() {
                if let Some((o, r)) = push(
                    ledger,
                    &gobj,
                    "execute",
                    "hoi4_army_plan",
                    json!({"army": g, "execute": true}),
                    format!("{}:execute:since{since}", p.op),
                    4.0,
                    EXECUTE_SETTLE,
                    format!(
                        "{}: the group's plan executes (not executing since hour {since})",
                        p.op
                    ),
                ) {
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
            let not_exec: Vec<&str> = armies
                .iter()
                .filter(|a| !a.executing)
                .map(|a| a.name.as_str())
                .collect();
            let form_failed = if ex_fails >= 2 {
                format!("group execute ({ex_fails} failures, {ex_code})")
            } else if per_army_off {
                "group offensive (no group plan to execute)".to_string()
            } else if idle_day {
                "group execute (not executing for a game day)".to_string()
            } else {
                String::new()
            };
            records.push(json!({"kind": "fault", "fault": if idle_day { "group_not_executing" } else { "order_form_replaced" },
                "code": if idle_day { "group_not_executing".to_string() } else { ex_code.clone() }, "operation": p.op, "group": g,
                "hour": hour, "since": since, "not_executing": not_exec, "form_failed": form_failed,
                "replacement": if per_army_ex { "execute per army" } else { "group execute" }, "orders": sent,
                "reason": "at war in an active operation, armies of the group not executing: the next form of execute went in the same hour"}));
        }
    }
    // THE GROUP HOLDS ONCE ITS ARMY ATTACKS ON ITS OWN (owner, "Attack width"): a group's own
    // offensive goes no more once the group's mobile army on the main axis reads an offensive of
    // its own holding divisions (another army's own line does not end it); before that the group's offensive stands, so
    // nobody ever stops attacking in between. One row a group and game day names the army and
    // the divisions on its own arrow.
    let own_attack = |p: &GroupPlan| -> Option<(String, u32)> {
        p.armies
            .iter()
            .filter(|a| plans.mobile.contains(*a))
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .find_map(|a| {
                let d: u32 = a
                    .orders
                    .iter()
                    .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
                    .filter(|o| o.kind == "offensive")
                    .map(|o| o.divisions)
                    .sum();
                (d > 0).then(|| (a.name.clone(), d))
            })
    };
    let holding: BTreeMap<String, (String, u32)> = plans
        .iter()
        .filter_map(|p| own_attack(p).map(|x| (p.group.clone(), x)))
        .collect();
    if !holding.is_empty() {
        let day = hour.div_euclid(DAY);
        let dropped: Vec<Order> = orders
            .iter()
            .filter(|o| {
                o.tool == "hoi4_army_offensive"
                    && o.args["army"]
                        .as_str()
                        .is_some_and(|g| holding.contains_key(g))
            })
            .cloned()
            .collect();
        for o in &dropped {
            ledger.sent.retain(|_, s| s.order_id != o.id);
        }
        orders.retain(|o| !dropped.iter().any(|d| d.id == o.id));
        for (g, (army, divs)) in &holding {
            if ledger
                .gate
                .get(&format!("group_holds|{g}"))
                .is_none_or(|d| d.0 != day)
            {
                ledger.gate.insert(format!("group_holds|{g}"), (day, 0, 0));
                let n = dropped
                    .iter()
                    .filter(|o| o.args["army"] == json!(g))
                    .count();
                records.push(json!({"kind": "group_holds", "hour": hour, "group": g, "chosen": "hold", "attacking_army": army, "own_arrow_divisions": divs,
                    "group_offensives_not_sent": n,
                    "reason": "an army of the group attacks on its own front and arrow with divisions read: the group's front only holds"}));
            }
        }
    }
    (orders, records)
}

/// Why a stalled attack keeps its arrow rather than a re-plan, as (cause, reason); None: re-plan.
pub fn replan_declined(
    war: Option<&WarRead>,
    front_short: bool,
    unmanned_before: bool,
) -> Option<(&'static str, String)> {
    if front_short {
        return Some(("front_short", "the group's front is short of its free divisions: they are put on it; a new arrow would not man it".into()));
    }
    let r = war?;
    if let Some(s) = r.supply.filter(|s| *s < r.min_supply) {
        return Some(("supply", format!("the border's supply {s:.2} is under the operation's line {:.2}: the stall is supply, not the arrow", r.min_supply)));
    }
    // ONLY AN ARROW WHOSE ODDS NOW CLEAR THE LINE IS WORTH ITS PLANNING (campaign game 6: one
    // 71-division arrow stood at progress 0 of 1 for 45 days, kept five times at odds 0.41-0.57
    // under the line 0.65 because a new drawing would read lower still): an arrow under the line
    // now is replaced whatever the redrawn odds read
    match r.odds_now_and_redrawn() {
        Some((now, after)) if now >= r.attack_line && after < r.attack_line => Some(("planning_loss", format!(
            "odds {now:.2} at the planning held, {after:.2} with it gone, under the attack line {:.2}: the arrow and its planning are kept", r.attack_line))),
        None if unmanned_before => Some(("unread_after_unmanned", "the last re-plan's arrow stood without divisions and no odds are read: the arrow is kept".into())),
        _ => None,
    }
}

/// What more force the group can put on its objective's offensive, read when the attack's pace
/// is short of the deadline (see simple_war: the stall answer).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForceRead {
    /// the group's divisions the closing arm or an operation's stall answer orders (never in the
    /// pool: one stall answer per division)
    pub arm_owns: u32,
    /// the live arrow the force goes to (the one toward the group's objective, else the one
    /// holding most divisions) and its divisions
    pub arrow: Option<(i64, u32)>,
    /// the group's divisions off every offensive that may go to it, by the root they leave
    /// (None: on no root of the group)
    pub pool: Vec<(String, Option<i64>)>,
    /// the divisions wanted on the arrow by the pace read (days to capitulation against the days
    /// left); None: no pace read, every division of the pool
    pub want: Option<u32>,
    /// why no force can go (the redraw is the answer): no_arrow, supply, no_divisions_left,
    /// assign_refused, assign_no_effect (the same divisions still off the offensive a pace day after);
    /// supply_unknown counts against both the force and the redraw
    pub cannot: Option<&'static str>,
}

impl ForceRead {
    /// The divisions that go now: the pool up to what the pace wants.
    pub fn sent(&self) -> Vec<String> {
        let n = self
            .want
            .map_or(self.pool.len(), |x| (x as usize).min(self.pool.len()));
        self.pool.iter().take(n).map(|x| x.0.clone()).collect()
    }

    /// The read says more force cannot reach the objective: only then may it be redrawn.
    pub fn redraw_allowed(&self) -> bool {
        matches!(
            self.cannot,
            Some(
                "no_arrow" | "supply" | "no_divisions_left" | "assign_refused" | "assign_no_effect"
            )
        )
    }
}

/// THE FORCE THE GROUP HOLDS OFF ITS OFFENSIVE (four war beds: 108-365 division-days of the
/// attacking group stood off its offensive while the pace read said 300-900 days to the enemy's
/// capitulation; the capital was attacked by 2-4 of 19-22 divisions while a front without an
/// offensive held 16): the group's divisions on no root, on a rear root, and on a root without an
/// offensive beyond one per province of its line (a line province left empty is a gap), never in
/// combat or under an order of another hand within a game day. The pace read sets how many: the
/// arrow's divisions scaled by days to capitulation over days left (no pace read: all of them).
/// Supply under the operation's line, or not read, holds the force; a pool of none or no arrow
/// lets the objective be redrawn.
#[allow(clippy::too_many_arguments)]
pub fn force_read(
    w: &World,
    p: &GroupPlan,
    ledger: &Ledger,
    hour: GameHour,
    war: Option<&WarRead>,
    to_cap: Option<f64>,
    left: Option<f64>,
    target: Option<i64>,
    arm: &BTreeSet<String>,
) -> ForceRead {
    let g = &p.group;
    let live: Vec<&super::world::PlanOrder> = group_arrows(w, g)
        .into_iter()
        .filter(|o| arrow_live(w, p, o))
        .collect();
    let obj = ledger.group_objective.get(g).copied().or(p.objective);
    let arrow = match target {
        Some(t) => live.iter().find(|o| o.id == t).copied(),
        None => live
            .iter()
            .find(|o| obj.is_some_and(|s| o.states.contains(&s)))
            .copied()
            .or_else(|| {
                live.iter()
                    .max_by(|a, b| a.divisions.cmp(&b.divisions).then(b.id.cmp(&a.id)))
                    .copied()
            }),
    };
    let mut out = ForceRead {
        arrow: arrow.map(|a| (a.id, a.divisions)),
        ..Default::default()
    };
    let Some(arrow) = arrow else {
        out.cannot = Some("no_arrow");
        return out;
    };
    let roots: Vec<&super::world::PlanOrder> = w
        .groups
        .iter()
        .filter(|x| &x.name == g)
        .flat_map(|x| x.orders.iter())
        .filter(|o| o.kind == "front")
        .collect();
    // on an offensive: an arrow's divisions and a covered root's (the attack share's own count)
    let mut attacking: BTreeSet<&str> = live
        .iter()
        .flat_map(|o| o.division_ids.iter().map(String::as_str))
        .collect();
    for r in roots.iter().filter(|r| root_covered(w, r)) {
        attacking.extend(r.division_ids.iter().map(String::as_str));
    }
    let busy = |id: &str| {
        let k = format!("division:{id}|");
        ledger
            .sent
            .range(k.clone()..)
            .take_while(|(key, _)| key.starts_with(&k))
            .any(|(_, s)| hour - s.hour < SETTLE)
    };
    // one stall answer per division: a mobile division (fast, or of a mobile army) is the closing
    // arm's, a division the operation's stall answer moves or rotates is that answer's
    let owned = |id: &str| arm.contains(id);
    let usable = |id: &str| {
        !attacking.contains(id)
            && !owned(id)
            && w.div_index.get(id).is_some_and(|i| !w.divs[*i].in_combat)
            && !busy(id)
    };
    let mut on_root: BTreeSet<&str> = BTreeSet::new();
    for r in roots.iter().filter(|r| !root_covered(w, r)) {
        on_root.extend(r.division_ids.iter().map(String::as_str));
        let keep = if rear_root(w, p, r) {
            0
        } else {
            r.provinces.len()
        };
        let mut ids: Vec<&String> = r.division_ids.iter().filter(|d| usable(d)).collect();
        ids.sort();
        out.pool
            .extend(ids.into_iter().skip(keep).map(|d| (d.clone(), Some(r.id))));
    }
    let mut free: Vec<String> = p
        .armies
        .iter()
        .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
        .flat_map(|a| a.divs.iter().filter_map(|d| w.divs.get(*d)))
        .filter(|d| {
            !on_root.contains(d.id.as_str())
                && !roots.iter().any(|r| r.division_ids.contains(&d.id))
                && usable(&d.id)
        })
        .map(|d| d.id.clone())
        .collect();
    free.sort();
    free.dedup();
    out.arm_owns = p
        .armies
        .iter()
        .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
        .flat_map(|a| a.divs.iter().filter_map(|d| w.divs.get(*d)))
        .filter(|d| owned(&d.id))
        .count() as u32;
    // free divisions first: they leave no line
    let rooted = std::mem::take(&mut out.pool);
    out.pool = free.into_iter().map(|d| (d, None)).chain(rooted).collect();
    out.want = match (to_cap, left) {
        (Some(c), Some(l)) if l > 0.0 => Some(
            ((f64::from(arrow.divisions.max(1)) * (c / l - 1.0))
                .ceil()
                .max(0.0)) as u32,
        ),
        _ => None,
    };
    match war.map(|r| (r.supply, r.min_supply)) {
        Some((Some(s), min)) if s < min => out.cannot = Some("supply"),
        Some((None, _)) | None => out.cannot = Some("supply_unknown"),
        _ if out.pool.is_empty() => out.cannot = Some("no_divisions_left"),
        _ => {}
    }
    out
}

/// THE ONE STALL ANSWER PER DIVISION (owner: one execution path per formation): the mobile
/// divisions (fast, or of a mobile army) belong to the operation's closing arm (ops::mobile_aim,
/// ops::stall_pass), and so does every division an operation's open stall answer moves or
/// rotates out; every other division of the group is the force read's ([`force_read`]).
pub fn closing_arm_owned(w: &World, plans: &GroupPlans) -> BTreeSet<String> {
    w.divs
        .iter()
        .filter(|d| d.fast || d.army.as_ref().is_some_and(|a| plans.mobile.contains(a)))
        .map(|d| d.id.clone())
        .chain(plans.stall_held.iter().cloned())
        .collect()
}

/// The group's attacking roots' divisions, its divisions free off them and its total, when the
/// roots hold fewer than the group's free divisions (see simple_war).
fn front_short(
    w: &World,
    p: &GroupPlan,
    ledger: &Ledger,
    roots: &[&super::world::PlanOrder],
    hour: GameHour,
) -> Option<(u32, u32, u32)> {
    if roots.is_empty() {
        return None;
    }
    let ids: BTreeSet<i64> = w
        .groups
        .iter()
        .filter(|x| x.name == p.group)
        .flat_map(|x| x.orders.iter())
        .flat_map(|o| std::iter::once(o.id).chain(o.children.iter().map(|c| c.id)))
        .collect();
    let on: u32 = roots.iter().map(|r| r.divisions).sum();
    let divs: Vec<&super::world::Div> = p
        .armies
        .iter()
        .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
        .flat_map(|a| a.divs.iter().filter_map(|d| w.divs.get(*d)))
        .collect();
    let total = divs.len() as u32;
    // a division released from its pocket task is free whatever its last close move
    let busy = |d: &super::world::Div| {
        if ledger.pocket_released.contains_key(&d.id) {
            return false;
        }
        let k = format!("division:{}|", d.id);
        ledger
            .sent
            .range(k.clone()..)
            .take_while(|(key, _)| key.starts_with(&k))
            .any(|(_, s)| hour - s.hour < SETTLE)
    };
    // (on a front = listed by one of the group's orders; a read without the lists judges nothing)
    let listed: BTreeSet<&str> = w
        .groups
        .iter()
        .filter(|x| x.name == p.group)
        .flat_map(|x| x.orders.iter())
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .flat_map(|o| o.division_ids.iter().map(String::as_str))
        .collect();
    if listed.is_empty() {
        return None;
    }
    let free = divs
        .iter()
        .filter(|d| {
            !ledger.cut_off.contains(&d.id)
                && !listed.contains(d.id.as_str())
                && d.plan_order.is_none_or(|o| !ids.contains(&o))
                && !d.in_combat
                && !busy(d)
        })
        .count() as u32;
    (free > 0 && on < total).then_some((on, free, total))
}

/// The group's divisions released from a pocket task after `since` (the group's last distribute;
/// None: any), with the hour each was released.
fn released_since(
    w: &World,
    p: &GroupPlan,
    ledger: &Ledger,
    since: Option<GameHour>,
) -> Vec<(String, GameHour)> {
    p.armies
        .iter()
        .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
        .flat_map(|a| a.divs.iter().filter_map(|d| w.divs.get(*d)))
        .filter_map(|d| {
            ledger
                .pocket_released
                .get(&d.id)
                .map(|h| (d.id.clone(), *h))
        })
        .filter(|(_, h)| since.is_none_or(|s| *h > s))
        .collect()
}

/// The enemy state facing the group's roots nearest its objective that is not out (see simple_war).
fn facing_pick(
    w: &World,
    p: &GroupPlan,
    roots: &[&super::world::PlanOrder],
    out: &BTreeMap<StateId, String>,
) -> Option<StateId> {
    let mut best: Option<(f64, StateId)> = None;
    let obj = p.objective.and_then(|o| at(w, o));
    for r in roots {
        for (_, _, st) in root_forms(w, r, &p.enemies, p.objective) {
            if let [s] = st.as_slice() {
                if out.contains_key(s) {
                    continue;
                }
                let d = match (at(w, *s), obj) {
                    (Some((x, z)), Some((ox, oz))) => (x - ox).hypot(z - oz),
                    _ => f64::MAX,
                };
                if best.is_none_or(|b| d < b.0 || (d == b.0 && *s < b.1)) {
                    best = Some((d, *s));
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// Why a group's execute waits for its operation, or None when it may go (see simple_war).
/// `begun`: the group's attack under this operation has executed before (a re-plan's successor).
///
/// AN ATTACK THAT HAS BEGUN IS NOT HELD BECAUSE ITS OPERATION IS (BACK) IN PREPARE (a campaign:
/// 153 divisions under three groups stood five weeks; a group whose attack had executed drew a
/// re-plan successor while its operation sat in Prepare under a planner hold, and the successor
/// was held every day after): only a first attack waits for the operation and the attack line.
pub fn execute_held(r: &WarRead, begun: bool) -> Option<String> {
    let clears = r.clears_line();
    match (r.prepare, r.computed, clears) {
        (_, _, Some(true)) => None,
        // an attack under way is not held again, whatever its operation's phase: the operation
        // back in Prepare (a re-plan, a directive) does not stop it; a bleeding attack is stopped
        // by the axis halt rule, not here
        (_, _, _) if begun => None,
        (true, _, Some(false)) => Some(format!("the operation waits in Prepare and the border's odds {:.2} are under its attack line {:.2}: the front and offensive stand, the execute waits for the operation", r.odds.map_or(0.0, |o| o.0.p), r.attack_line)),
        (true, _, None) => Some("the operation waits in Prepare and no odds are read on the group's border: the execute waits for the operation".to_string()),
        (false, true, Some(false)) => Some(format!("a computed operation's attack at odds {:.2}, under its attack line {:.2}: no execute where the odds do not carry it", r.odds.map_or(0.0, |o| o.0.p), r.attack_line)),
        (false, _, _) => None,
    }
}

/// The group offensive's arguments: ONE objective. The game takes a group's offensive only as one
/// objective under its split-0 front: with a states list (a line through the objective and its
/// neighbours) it was refused army_group_not_army in five live wars, and the same cause was
/// refused again every hour after; the group's next objective goes as a new offensive instead.
fn group_line(p: &GroupPlan, obj: StateId) -> Value {
    json!({"army": p.group, "state_id": obj})
}

/// Whether a root front stands in the rear: it names line states, none held by another
/// controller, none on the operation's border and none touched by an enemy-held state (the wars
/// read's own adjacency; an interior state the reads never name is ours).
pub(super) fn rear_root(w: &World, p: &GroupPlan, r: &super::world::PlanOrder) -> bool {
    let other = |s: StateId| {
        w.controller(s)
            .is_some_and(|c| Some(c) != w.player.as_deref())
    };
    !r.states.is_empty()
        && r.states.iter().all(|s| {
            !other(*s) && !p.border.contains(s) && !w.touch.values().any(|own| own.contains(s))
        })
}

/// Whether a root front carries a live offensive with divisions.
fn root_covered(w: &World, r: &super::world::PlanOrder) -> bool {
    r.children
        .iter()
        .any(|c| c.kind == "offensive" && c.states.iter().any(|s| !w.is_own(*s)))
}

/// A root front's offensive forms in order: one line across the enemy states facing it (side by
/// side along the root's line), then each of them alone, nearest the war's objective first.
/// (name, args, states)
fn root_forms(
    w: &World,
    r: &super::world::PlanOrder,
    enemies: &[String],
    objective: Option<StateId>,
) -> Vec<(String, Value, Vec<StateId>)> {
    let enemy = |s: StateId| {
        !w.is_own(s)
            && w.states
                .get(&s)
                .and_then(|x| x.owner.as_deref())
                .is_some_and(|o| enemies.iter().any(|e| e == o))
    };
    let mut facing: BTreeSet<StateId> = BTreeSet::new();
    // the enemy states that touch the root's own line (the wars read's adjacency, not the
    // country-wide links, which join every border state to every other)
    for s in &r.states {
        if enemy(*s) {
            facing.insert(*s);
        }
    }
    for (e, own) in &w.touch {
        if enemy(*e) && own.iter().any(|o| r.states.contains(o)) {
            facing.insert(*e);
        }
    }
    if facing.is_empty() {
        return Vec::new();
    }
    let obj = objective.and_then(|o| at(w, o));
    let dist = |s: StateId| match (at(w, s), obj) {
        (Some((x, z)), Some((ox, oz))) => (x - ox).hypot(z - oz),
        _ => f64::MAX,
    };
    let mut near: Vec<StateId> = facing.iter().copied().collect();
    near.sort_by(|a, b| dist(*a).total_cmp(&dist(*b)).then(a.cmp(b)));
    let mut out = Vec::new();
    if near.len() >= 2 {
        // side by side along the root's own line: projected on the line from its first state to its last
        let ends: Vec<(f64, f64)> = r.states.iter().filter_map(|s| at(w, *s)).collect();
        let mut line: Vec<StateId> = near.iter().copied().take(12).collect();
        if let (Some(a), Some(b)) = (ends.first(), ends.last()) {
            let (dx, dz) = (b.0 - a.0, b.1 - a.1);
            let pr = |s: StateId| {
                at(w, s)
                    .map(|(x, z)| (x - a.0) * dx + (z - a.1) * dz)
                    .unwrap_or(0.0)
            };
            line.sort_by(|x, y| pr(*x).total_cmp(&pr(*y)).then(x.cmp(y)));
        }
        out.push((
            format!(
                "line{}",
                line.iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
                    .join("-")
            ),
            json!({"army": "", "state_id": near[0], "states": line}),
            line,
        ));
    }
    for s in near {
        out.push((
            format!("state{s}"),
            json!({"army": "", "state_id": s}),
            vec![s],
        ));
    }
    out
}

/// The divisions-weighted mean planning bonus of the armies, when any is read above zero.
fn planning_of(armies: &[&super::world::Army]) -> Option<f64> {
    let n: usize = armies.iter().map(|a| a.divs.len().max(1)).sum();
    let p: f64 = armies
        .iter()
        .map(|a| a.planning * a.divs.len().max(1) as f64)
        .sum();
    (p > 0.0 && n > 0).then(|| (p / n as f64 * 1000.0).round() / 1000.0)
}

/// The day's attack read of one group (see simple_war).
#[allow(clippy::too_many_arguments)]
pub(super) fn attack_read(
    p: &GroupPlan,
    w: &World,
    ledger: &mut Ledger,
    hour: GameHour,
    roots: &[&super::world::PlanOrder],
    armies: &[&super::world::Army],
    executing: bool,
    records: &mut Vec<Value>,
) -> bool {
    let g = &p.group;
    if !executing && !ledger.attack_day.contains_key(g) {
        return false;
    }
    let surrender = p
        .enemies
        .iter()
        .filter_map(|e| w.surrender.get(e))
        .copied()
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let line_now = front_line(w, p, armies);
    let day = ledger
        .attack_day
        .entry(g.clone())
        .or_insert_with(|| control::AttackDay {
            start: hour,
            surrender: surrender.map(|s| s.0),
            line: line_now.clone(),
            ..Default::default()
        });
    day.read_hours += 1;
    if executing {
        day.executing_hours += 1;
    }
    let mut attacking = 0;
    if w.battles_read {
        // every battle we attack in, and those whose engaged divisions the armies read does not
        // place in any army (a picture whose battles and armies disagree shows here, not as 0)
        for b in w.battles.iter().filter(|b| b.we_attack) {
            day.all_attacking.insert(b.id);
            if !b.ours.divisions.iter().any(|(id, _)| {
                w.div_index
                    .get(id)
                    .and_then(|i| w.divs[*i].army.as_ref())
                    .is_some()
            }) {
                day.unplaced.insert(b.id);
            }
        }
        for b in w.battles.iter().filter(|b| b.we_attack) {
            let ours = b.ours.divisions.iter().any(|(id, _)| {
                w.div_index
                    .get(id)
                    .and_then(|i| w.divs[*i].army.as_ref())
                    .is_some_and(|a| p.armies.contains(a))
            });
            if ours {
                day.battles.insert(b.id);
                attacking += 1;
            }
        }
        if attacking > 0 {
            day.battle_hours += 1;
        }
    }
    if hour - day.start < DAY {
        return false;
    }
    let day = ledger
        .attack_day
        .insert(
            g.clone(),
            control::AttackDay {
                start: hour,
                surrender: surrender.map(|s| s.0),
                line: line_now.clone(),
                ..Default::default()
            },
        )
        .unwrap_or_default();
    // the share of the group's divisions on a front that carries an offensive: the roots, else
    // the armies' own plans (the per-army form)
    let (on_off, all) = if !roots.is_empty() {
        // a covered root's divisions, and on a root without one those whose own army attacks
        let attacking: BTreeSet<&str> = armies
            .iter()
            .filter(|a| army_offensive(w, a))
            .map(|a| a.name.as_str())
            .collect();
        let on: u32 = roots
            .iter()
            .map(|r| {
                if root_covered(w, r) {
                    r.divisions
                } else {
                    r.division_ids
                        .iter()
                        .filter(|d| {
                            w.div_index
                                .get(*d)
                                .and_then(|i| w.divs[*i].army.as_deref())
                                .is_some_and(|a| attacking.contains(a))
                        })
                        .count() as u32
                }
            })
            .sum();
        (on, roots.iter().map(|r| r.divisions).sum::<u32>())
    } else {
        (
            armies
                .iter()
                .filter(|a| army_offensive(w, a))
                .map(|a| a.divs.len() as u32)
                .sum(),
            armies.iter().map(|a| a.divs.len() as u32).sum(),
        )
    };
    let share = if all > 0 {
        Some((on_off as f64 / all as f64 * 1000.0).round() / 1000.0)
    } else {
        None
    };
    let days = (hour - day.start) as f64 / DAY as f64;
    let rate = match (surrender, day.surrender) {
        (Some((now, _)), Some(then)) if days > 0.0 => Some((now - then) / days),
        _ => None,
    };
    let to_cap = match (surrender, rate) {
        (Some((now, limit)), Some(r)) if r > 0.0 => {
            Some(((limit - now).max(0.0) / r * 10.0).round() / 10.0)
        }
        _ => None,
    };
    let left = p
        .deadline
        .map(|d| ((d - hour) as f64 / DAY as f64 * 10.0).round() / 10.0);
    let battles_read = w.battles_read;
    // THE OFFENSIVE'S SHAPE A DAY (campaign game 6: 112-115 divisions on offensive, 7-10 attacks a
    // day, one arrow of 71): its axes (the live arrows) and divisions on each, the battles the
    // group attacks in, the attacks per division on offensive and the provinces the front left
    // behind, so a bed reads how much of the force the shape puts to work
    let axes: Vec<Value> = group_arrows(w, g).into_iter().filter(|o| arrow_live(w, p, o))
        .map(|o| json!({"id": o.id, "states": o.states, "divisions": o.divisions, "executing": o.executing})).collect();
    let advanced = day.line.iter().filter(|x| !line_now.contains(x)).count();
    let attacks = battles_read.then_some(day.battles.len());
    records.push(json!({"kind": "offensive_shape", "operation": p.op, "group": g, "hour": hour, "days": days,
        "axes": axes.len(), "divisions_per_axis": axes.iter().map(|a| a["divisions"].clone()).collect::<Vec<_>>(), "arrows": axes,
        "divisions_on_offensive": on_off, "attacks": attacks,
        "attacks_per_division_on_offensive": attacks.filter(|_| on_off > 0).map(|n| (n as f64 / f64::from(on_off) * 1000.0).round() / 1000.0),
        "line_provinces_left_behind": advanced}));
    records.push(json!({"kind": "attack_read", "operation": p.op, "group": g, "hour": hour, "days": days,
        "share_on_offensive": share, "divisions_on_offensive": on_off, "divisions": all,
        "enemies": p.enemies, "objective": p.objective,
        "battles_attacking": if battles_read { json!(day.battles.len()) } else { Value::Null },
        "battles_we_attack_any_army": if battles_read { json!(day.all_attacking.len()) } else { Value::Null },
        "battles_with_divisions_in_no_army": if battles_read { json!(day.unplaced.len()) } else { Value::Null },
        "hours_with_an_attack": if battles_read { json!(day.battle_hours) } else { Value::Null },
        "executing_hours": day.executing_hours, "read_hours": day.read_hours,
        "surrender": surrender.map(|s| s.0), "surrender_limit": surrender.map(|s| s.1), "surrender_per_day": rate,
        "days_to_capitulation": to_cap, "days_to_deadline": left, "planning": planning_of(armies)}));
    if battles_read && day.executing_hours == day.read_hours && day.battle_hours == 0 {
        records.push(json!({"kind": "fault", "fault": "executing_without_battle", "code": "executing_without_battle", "operation": p.op, "group": g,
            "hour": hour, "share_on_offensive": share,
            "reason": "the group's plan executed a whole game day and its divisions attacked in no battle: a front that executes is not an attack"}));
    }
    let mut stalled = false;
    if day.executing_hours > 0 {
        if let (Some(l), Some((now, limit))) = (left, surrender) {
            let short = match to_cap {
                Some(d) => d > l,
                None => now < limit,
            };
            if short {
                records.push(json!({"kind": "fault", "fault": "pace_short", "code": "pace_short", "operation": p.op, "group": g, "hour": hour,
                    "surrender": now, "surrender_per_day": rate, "days_to_capitulation": to_cap, "days_to_deadline": l, "share_on_offensive": share,
                    "reason": "at the day's pace of the enemy's surrender progress the war outlasts the operation's deadline"}));
                // A STALL: a whole day executing, the pace short of the deadline and the line
                // where it stood at the day's start (no ground moved), on a day that began after
                // the group's last re-plan was complete
                // (and none still running: a re-plan whose successor is awaited a game day ends
                // in the hour its stall day would be judged)
                let after_replan = ledger.replanned.get(g).is_none_or(|h| day.start > h.0)
                    && !ledger.replan.contains_key(g);
                stalled = day.executing_hours == day.read_hours
                    && !day.line.is_empty()
                    && day.line == line_now
                    && after_replan;
                if stalled {
                    records.push(json!({"kind": "fault", "fault": "attack_stalled", "code": "attack_stalled", "operation": p.op, "group": g, "hour": hour,
                        "days_to_capitulation": to_cap, "days_to_deadline": l, "line_provinces": line_now.len(),
                        "reason": "a whole game day executing with the pace short of the deadline and the front line where it stood: the attack is re-planned"}));
                }
            }
        }
    }
    stalled
}

/// The group's front line now: its root fronts' provinces, else its armies' own fronts'.
fn front_line(
    w: &World,
    p: &GroupPlan,
    armies: &[&super::world::Army],
) -> BTreeSet<super::world::ProvId> {
    let roots: BTreeSet<super::world::ProvId> = w
        .groups
        .iter()
        .filter(|g| g.name == p.group)
        .flat_map(|g| g.orders.iter())
        .filter(|o| o.kind == "front")
        .flat_map(|o| o.provinces.iter().copied())
        .collect();
    if !roots.is_empty() {
        return roots;
    }
    armies
        .iter()
        .flat_map(|a| a.orders.iter())
        .filter(|o| o.kind == "front")
        .flat_map(|o| o.provinces.iter().copied())
        .collect()
}

/// A front the read shows carrying no division: none counted, no division id, and the line read
/// with none on it (a front never read with its line is not judged), nor any of its offensives.
pub fn unmanned_front(o: &super::world::PlanOrder) -> bool {
    let none = |o: &super::world::PlanOrder| o.divisions == 0 && o.division_ids.is_empty();
    o.kind == "front" && o.on_line == Some(0) && none(o) && o.children.iter().all(none)
}

/// Whether the army holds a live offensive of its own (its plan or a line under it).
/// The one standing offensive the aimed army keeps: the first whose states hold the objective we
/// sent, else the first standing (one never sent by us is kept over none). None: nothing stands.
/// The day row of an army in an operation (kind `army_plan_day`): its fronts (states, divisions,
/// on the line), its live arrows (states, divisions, executing), the objective last sent, its
/// divisions, whether it executes and, when not, why (no front, an unmanned front, no arrow, the
/// group plan's execute, the execute not yet read back), and `stacked` when it holds more than one
/// live arrow. Pure.
pub fn army_day_row(
    w: &World,
    a: &super::world::Army,
    op: &str,
    hour: GameHour,
    objective: Option<StateId>,
    in_group: bool,
) -> Value {
    let live = |o: &super::world::PlanOrder| {
        o.kind == "offensive" && (o.states.is_empty() || o.states.iter().any(|s| !w.is_own(*s)))
    };
    let fronts: Vec<&super::world::PlanOrder> =
        a.orders.iter().filter(|o| o.kind == "front").collect();
    let arrows: Vec<&super::world::PlanOrder> = a
        .orders
        .iter()
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .filter(|o| live(o))
        .collect();
    let why_not = if a.executing {
        Value::Null
    } else if fronts.is_empty() {
        json!("no_front")
    } else if fronts.iter().all(|f| unmanned_front(f)) {
        json!("front_unmanned")
    } else if arrows.is_empty() {
        json!("no_arrow")
    } else if in_group {
        json!("group_plan_executes")
    } else {
        json!("execute_not_read_back")
    };
    json!({"kind": "army_plan_day", "army": a.name, "group": a.group, "operation": op, "hour": hour, "divisions": a.divs.len(),
        "fronts": fronts.iter().map(|f| json!({"id": f.id, "states": f.states, "divisions": f.divisions, "on_line": f.on_line})).collect::<Vec<_>>(),
        "arrows": arrows.iter().map(|o| json!({"id": o.id, "states": o.states, "divisions": o.divisions, "executing": o.executing})).collect::<Vec<_>>(),
        "stacked": arrows.len() > 1, "objective": objective, "executing": a.executing, "why_not": why_not, "in_group": in_group})
}

/// The stretch a mobile army's spearhead goes through in a broad advance: the one of its stretches
/// with the best attack odds by the assessment (`seg_p`: the attacker's share), only for a mobile
/// army whose role is broad and that holds more than one stretch. Pure.
fn spearhead_stretch(
    role: Role,
    mobile: bool,
    keys: &[String],
    seg_p: &dyn Fn(&str) -> f64,
) -> Option<String> {
    if !mobile || role != Role::Broad || keys.len() < 2 {
        return None;
    }
    keys.iter()
        .max_by(|a, b| seg_p(a).total_cmp(&seg_p(b)).then_with(|| b.cmp(a)))
        .cloned()
}

/// The standing offensives an army's pass cancels. The aimed arm: with `keep` None its arrow is
/// superseded (all go, in the pass its successor is drawn), with Some(kept) only the kept one
/// stays. Any other army cancels only a DUPLICATE of the kept one (its targets all inside the kept one's: the
/// war that ended with 5 offensives at one state), never a second arrow to other ground, whose
/// divisions would stand without a task (the Polish replay: 6 divisions of the mobile army idle a
/// day after their own arrow was cancelled beside the kept one, and again when a stalled arrow was
/// cancelled for its successor): its successor is kept once read and the duplicates of it go. Pure.
/// OFF until a cancelled duplicate's divisions are handed to the kept arrow in the same pass: the
/// Polish replay (poland-44c6e68b, no_idle_division) idled 6 divisions of the mobile army for a
/// day after their duplicate was cancelled; the day row's `stacked` names a stack meanwhile.
const DUPLICATES_GO: bool = false;

fn stacked_gone(
    standing: &[(i64, Vec<StateId>)],
    keep: Option<Option<i64>>,
    aimed: bool,
) -> Vec<i64> {
    let kept_states: Option<&Vec<StateId>> = keep
        .flatten()
        .and_then(|k| standing.iter().find(|s| s.0 == k))
        .map(|s| &s.1);
    standing
        .iter()
        .filter(|s| keep.is_none_or(|k| k != Some(s.0)))
        .filter(|s| {
            aimed
                || (DUPLICATES_GO
                    && kept_states
                        .is_some_and(|ks| !s.1.is_empty() && s.1.iter().all(|x| ks.contains(x))))
        })
        .map(|s| s.0)
        .collect()
}

fn superseded_keep(standing: &[(i64, Vec<StateId>)], sent: Option<StateId>) -> Option<i64> {
    standing
        .iter()
        .find(|s| sent.is_some_and(|o| s.1.contains(&o)))
        .or(standing.first())
        .map(|s| s.0)
}

fn army_offensive(w: &World, a: &super::world::Army) -> bool {
    let live = |o: &super::world::PlanOrder| {
        o.kind == "offensive" && !o.states.is_empty() && o.states.iter().any(|s| !w.is_own(*s))
    };
    a.orders
        .iter()
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .any(live)
}

/// An execute not read back within this many game hours is judged from the armies read again.
pub const EXECUTE_SETTLE: GameHour = 6;

#[cfg(test)]
mod arrow_tests {
    use super::super::world::{Group, PlanOrder};
    use super::*;

    fn arrow(id: i64, divisions: u32) -> PlanOrder {
        PlanOrder {
            id,
            kind: "offensive".into(),
            divisions,
            executing: true,
            states: vec![28],
            ..Default::default()
        }
    }

    /// A group front carrying `arrows`; the states 28.. below `objective` are taken (ours), the
    /// rest the enemy E's; the front's provinces follow the objective (the line moves forward).
    fn test_world(group: &str, arrows: Vec<PlanOrder>, objective: StateId) -> World {
        let mut w = World {
            player: Some("US".into()),
            groups: vec![Group {
                name: group.to_string(),
                orders: vec![PlanOrder {
                    id: 15,
                    kind: "front".into(),
                    divisions: 24,
                    provinces: vec![objective * 100],
                    children: arrows,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        for s in 27..32 {
            let c = if s < objective { "US" } else { "E" };
            w.states.insert(
                s,
                super::super::world::StateInfo {
                    id: s,
                    owner: Some("E".into()),
                    controller: Some(c.into()),
                    ..Default::default()
                },
            );
        }
        w
    }

    /// Forty game days of a group whose executing arrow holds every division of its front (cut
    /// from a live Poland bed: 55 of 56 group offensives came back without divisions, each new
    /// arrow beside the one holding the front's 24 divisions, three a game day for 40 days; 30
    /// empty arrows piled on one front). The objective changes twice; the game, as there, makes a
    /// new arrow empty while another holds the divisions. Break before make: no arrow is drawn
    /// while another stands, the holders go first, and the arrows drawn stay within the objective
    /// changes (one drawing each; one redraw and then a fault row where the game still hands none).
    fn run(empty_on_clear: bool) -> (u32, u32, u32, Vec<Value>, Vec<GameHour>) {
        let p = GroupPlan {
            op: "op".into(),
            group: "Army Group 1".into(),
            enemies: vec!["E".into()],
            armies: BTreeSet::new(),
            border: BTreeSet::new(),
            objective: Some(28),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let gobj = "group:Army Group 1";
        let mut arrows = vec![arrow(19, 24), arrow(22, 0), arrow(26, 0)];
        let mut ledger = Ledger::default();
        let (mut posts, mut removals, mut beside) = (0, 0, 0);
        let mut records = Vec::new();
        let mut next_id = 100;
        let mut draw_lag = Vec::new();
        for hour in (0..40 * 24).step_by(2) {
            let objective = if hour < 300 {
                28
            } else if hour < 600 {
                29
            } else {
                30
            };
            // the objective changes because the last one was taken: its state is ours, and the
            // front line moved with it
            let w = test_world(&p.group, arrows.clone(), objective);
            // the game's answers to the last pass
            for s in ledger
                .sent
                .values_mut()
                .filter(|s| s.state == SentState::Pending)
            {
                s.state = if s.cause.contains(":remove:") {
                    SentState::Applied
                } else {
                    SentState::Refused(control::JUDGED.into())
                };
            }
            let mut orders = Vec::new();
            arrow_clear(&w, &mut ledger, &p, hour, false, &mut orders, &mut records);
            // the lane wants a new arrow whenever the objective is not the one the arrows carry
            let carried = arrows
                .iter()
                .any(|a| a.divisions > 0 && a.states == vec![objective]);
            // the lane draws the new arrow in the pass that clears the field; the game runs the
            // pass's orders in sequence (its removals first, then the drawing)
            let clear =
                !carried && arrow_clear(&w, &mut ledger, &p, hour, true, &mut orders, &mut records);
            for o in orders
                .iter()
                .filter(|o| o.args.get("delete_order").is_some())
            {
                removals += 1;
                let id = o.args["delete_order"].as_i64().unwrap();
                arrows.retain(|a| a.id != id);
            }
            if clear {
                let front: BTreeSet<super::super::world::ProvId> =
                    w.groups[0].orders[0].provinces.iter().copied().collect();
                if let Some(cause) = arrow_cause(
                    &mut ledger,
                    &p,
                    hour,
                    &format!("op:offensive:{objective}"),
                    &front,
                    if w.groups[0].orders[0]
                        .children
                        .iter()
                        .any(|a| a.divisions > 0)
                    {
                        Manned::Drawn
                    } else {
                        Manned::No
                    },
                    &mut records,
                ) {
                    let key = format!("{gobj}|offensive");
                    ledger.sent.insert(
                        key,
                        Sent {
                            hour,
                            cause,
                            state: SentState::Pending,
                            order_id: format!("o{hour}"),
                        },
                    );
                    ledger.arrow_draws.entry(p.group.clone()).or_default().1 += 1;
                    posts += 1;
                    beside += arrows.iter().filter(|a| a.divisions > 0).count() as u32;
                    let held = arrows.iter().any(|a| a.divisions > 0);
                    arrows.push(PlanOrder {
                        states: vec![objective],
                        ..arrow(next_id, if empty_on_clear || held { 0 } else { 24 })
                    });
                    next_id += 1;
                    if objective != 28 {
                        draw_lag.push(hour - if objective == 29 { 300 } else { 600 });
                    }
                }
            }
        }
        (posts, removals, beside, records, draw_lag)
    }

    #[test]
    fn no_arrow_is_drawn_beside_one_holding_the_front_and_draws_stay_within_objective_changes() {
        let (posts, removals, beside, records, lag) = run(false);
        eprintln!("posts {posts} removals {removals} beside {beside} lag {lag:?}");
        // the holder's removal and the next objective's arrow go in the same pass: no hour lost
        assert_eq!(
            lag,
            vec![0, 0],
            "the new arrow is drawn in the pass the objective changed"
        );
        assert_eq!(
            beside, 0,
            "an arrow drawn beside one that holds the front's divisions"
        );
        assert_eq!(
            posts, 2,
            "one arrow per objective change (the first objective is carried by the holder)"
        );
        assert!(
            removals >= 3,
            "the empty arrows and the holders went first: {removals}"
        );
        assert!(!records
            .iter()
            .any(|r| r["fault"] == "offensive_no_divisions"));
    }

    /// A group whose offensive the game does not make (a live Poland bed: "its own path search
    /// found no way", 53 times, the objective rotating between three states): after the drawing
    /// and its redraw nothing goes from the same front for any objective; a moved front draws again.
    #[test]
    fn an_offensive_the_game_does_not_make_is_not_sent_again_from_an_unchanged_front() {
        let p = GroupPlan {
            op: "op".into(),
            group: "Army Group 1".into(),
            enemies: vec!["E".into()],
            armies: BTreeSet::new(),
            border: BTreeSet::new(),
            objective: Some(72),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let key = "group:Army Group 1|offensive".to_string();
        let mut ledger = Ledger::default();
        let mut records = Vec::new();
        let front: BTreeSet<super::super::world::ProvId> = [3583].into_iter().collect();
        let mut posts = Vec::new();
        for (i, obj) in [72, 72, 10, 88, 72, 10, 88, 10].iter().enumerate() {
            let hour = i as GameHour * SETTLE;
            if let Some(cause) = arrow_cause(
                &mut ledger,
                &p,
                hour,
                &format!("op:offensive:{obj}"),
                &front,
                Manned::No,
                &mut records,
            ) {
                posts.push(cause.clone());
                ledger.sent.insert(
                    key.clone(),
                    Sent {
                        hour,
                        cause,
                        state: SentState::Refused("no_order".into()),
                        order_id: format!("o{i}"),
                    },
                );
                ledger.arrow_draws.entry(p.group.clone()).or_default().1 += 1;
            }
        }
        let faults = records
            .iter()
            .filter(|r| r["fault"] == "offensive_no_divisions")
            .count();
        assert_eq!(
            posts,
            vec![
                "op:offensive:72".to_string(),
                "op:offensive:72:redraw".to_string()
            ],
            "re-sent while nothing changed: {posts:?}"
        );
        assert_eq!(faults, 1, "one fault row, never a repeat");
        // the front line moved: the count restarts
        let moved: BTreeSet<super::super::world::ProvId> = [3583, 3584].into_iter().collect();
        assert_eq!(
            arrow_cause(
                &mut ledger,
                &p,
                100 * SETTLE,
                "op:offensive:10",
                &moved,
                Manned::No,
                &mut records
            )
            .as_deref(),
            Some("op:offensive:10")
        );
    }

    /// The arrow removal before a drawing keeps a manned arrow into the enemy and removes the
    /// empty one and the manned one whose target is ours.
    #[test]
    fn a_manned_arrow_into_the_enemy_is_kept_by_the_clearing() {
        let p = GroupPlan {
            op: "op".into(),
            group: "Army Group 1".into(),
            enemies: vec!["E".into()],
            armies: BTreeSet::new(),
            border: BTreeSet::new(),
            objective: Some(29),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let w = test_world(
            &p.group,
            vec![
                PlanOrder {
                    states: vec![29],
                    ..arrow(7, 44)
                },
                arrow(8, 20),
                PlanOrder {
                    states: vec![30],
                    ..arrow(9, 0)
                },
            ],
            29,
        );
        let mut ledger = Ledger::default();
        let (mut orders, mut records) = (Vec::new(), Vec::new());
        assert!(arrow_clear(
            &w,
            &mut ledger,
            &p,
            10,
            true,
            &mut orders,
            &mut records
        ));
        let gone: Vec<i64> = orders
            .iter()
            .filter_map(|o| o.args["delete_order"].as_i64())
            .collect();
        assert_eq!(gone, vec![8, 9], "the arrow at our state 28 and the empty one go; the manned arrow at the enemy's 29 stays");
        assert_eq!(group_offensive(&w, &p), Some(vec![29]));
        // an owner not read counts as the enemy's: the arrow stays live
        let mut w2 = w.clone();
        w2.states.remove(&29);
        assert_eq!(group_offensive(&w2, &p), Some(vec![29]));
    }

    #[test]
    fn an_arrow_empty_on_a_clear_field_is_redrawn_once_then_a_fault_row() {
        let (posts, _, beside, records, _) = run(true);
        let faults = records
            .iter()
            .filter(|r| r["fault"] == "offensive_no_divisions")
            .count();
        eprintln!("posts {posts} faults {faults}");
        assert_eq!(beside, 0);
        assert_eq!(
            posts, 4,
            "a drawing and one redraw per objective change: {posts}"
        );
        assert_eq!(
            faults, 2,
            "one fault row per objective change, never a repeat"
        );
    }
}

#[cfg(test)]
mod war_gate_tests {
    use super::super::odds::{GroundRules, Odds};
    use super::super::world::{Group, PlanOrder};
    use super::*;

    /// Campaign game 5 on head 34585681, war day 196 (DR:28541, GA army_offensive at state 16):
    /// Army Group 3's front with its offensive into the second enemy's state 16 stood unexecuted
    /// while that war's operation waited in Prepare (no prepare_ready row); the lane executed it in
    /// the same pass and the losses ran 69 984 own to 53 821 theirs.
    fn france_front() -> (GroupPlan, World) {
        let p = GroupPlan {
            op: "op_france".into(),
            group: "Army Group 3".into(),
            enemies: vec!["FRA".into()],
            armies: BTreeSet::new(),
            border: [42].into_iter().collect(),
            objective: Some(16),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let off = PlanOrder {
            id: 31,
            kind: "offensive".into(),
            divisions: 18,
            executing: false,
            states: vec![16],
            ..Default::default()
        };
        let mut w = World {
            player: Some("GER".into()),
            groups: vec![Group {
                name: p.group.clone(),
                orders: vec![PlanOrder {
                    id: 30,
                    kind: "front".into(),
                    divisions: 18,
                    states: vec![42],
                    provinces: vec![4200],
                    children: vec![off],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        w.states.insert(
            16,
            super::super::world::StateInfo {
                id: 16,
                owner: Some("FRA".into()),
                controller: Some("FRA".into()),
                ..Default::default()
            },
        );
        w.states.insert(
            42,
            super::super::world::StateInfo {
                id: 42,
                owner: Some("GER".into()),
                controller: Some("GER".into()),
                ..Default::default()
            },
        );
        (p, w)
    }

    fn read(prepare: bool, computed: bool, p: Option<f64>) -> WarRead {
        WarRead {
            prepare,
            computed,
            odds: p.map(|p| {
                (
                    Odds {
                        p,
                        ratio: 1.0,
                        route: "closed_form",
                    },
                    0.1,
                )
            }),
            attack_line: 0.65,
            rules: GroundRules::vanilla(),
            min_supply: 0.5,
            supply: None,
        }
    }

    fn executes(r: Option<WarRead>) -> (bool, Vec<Value>) {
        let (p, w) = france_front();
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        if let Some(r) = r {
            plans.read.insert(p.group.clone(), r);
        }
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "group:Army Group 3|front".into(),
            Sent {
                hour: 0,
                cause: "op_france:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4700);
        (
            orders.iter().any(|o| o.args["execute"] == json!(true)),
            recs,
        )
    }

    #[test]
    fn a_group_under_an_operation_in_prepare_executes_only_when_its_odds_clear_the_line() {
        let (ex, recs) = executes(Some(read(true, false, Some(0.41))));
        assert!(
            !ex,
            "the operation waits in Prepare and the odds are under the line: no execute"
        );
        assert!(
            recs.iter()
                .any(|r| r["kind"] == "execute_held" && r["prepare"] == json!(true)),
            "one row names the hold: {recs:?}"
        );
        assert!(
            !recs.iter().any(|r| r["fault"] == "group_not_executing"),
            "a hold is no idle fault"
        );
        assert!(
            !executes(Some(read(true, false, None))).0,
            "Prepare with no odds read: the operation decides"
        );
        assert!(
            executes(Some(read(true, false, Some(0.7)))).0,
            "odds over the line: the plan executes in Prepare"
        );
        assert!(
            executes(Some(read(false, false, Some(0.41)))).0,
            "past Prepare: the operation's own phase stands behind it"
        );
        assert!(
            !executes(Some(read(false, true, Some(0.41)))).0,
            "a computed operation's attack under the line: no execute"
        );
        assert!(
            executes(Some(read(false, true, None))).0,
            "a computed attack with no odds read: no gate on what is not read"
        );
        assert!(
            executes(None).0,
            "no war read (a replay of the armies alone): as before"
        );
    }

    /// War beds v1203-borders-3 (three runs on head 75d49210): every execute_held row came after
    /// the group's first execute of the war, on a re-plan's successor (bed 1133: Army Group 3, 69
    /// divisions, odds 0.58-0.65 under the line 0.65, 5 days; bed 1105: Army Group 1, odds
    /// 0.23-0.54, 17 days). The attack the group has under way executes its successor arrow.
    #[test]
    fn a_re_planned_attack_under_way_executes_its_successor_under_the_line() {
        let (p, mut w) = france_front();
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        plans
            .read
            .insert(p.group.clone(), read(false, true, Some(0.62)));
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "group:Army Group 3|front".into(),
            Sent {
                hour: 0,
                cause: "op_france:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
        // the war's first attack executes (the declaring hour's execute read back)
        w.groups[0].orders[0].executing = true;
        w.groups[0].orders[0].children[0].executing = true;
        let _ = simple_war(&plans, &w, &mut ledger, 4700);
        // a re-plan drew the successor: the group reads not executing, odds under the line
        w.groups[0].orders[0].executing = false;
        w.groups[0].orders[0].children[0] = PlanOrder {
            id: 32,
            kind: "offensive".into(),
            divisions: 18,
            executing: false,
            states: vec![16],
            ..Default::default()
        };
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4700 + DAY);
        assert!(
            orders.iter().any(|o| o.args["execute"] == json!(true)),
            "the attack under way executes its successor: {recs:?}"
        );
        assert!(
            !recs.iter().any(|r| r["kind"] == "execute_held"),
            "no hold on an attack under way: {recs:?}"
        );
        // another operation's attack on the same group was never begun: the computed hold stands
        let mut q = p.clone();
        q.op = "computed:FRA".into();
        let mut plans = GroupPlans::of(std::slice::from_ref(&q));
        plans
            .read
            .insert(q.group.clone(), read(false, true, Some(0.62)));
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4700 + 2 * DAY);
        assert!(
            !orders.iter().any(|o| o.args["execute"] == json!(true)),
            "an attack not yet begun stays held: {recs:?}"
        );
        assert!(
            execute_held(&read(true, true, Some(0.41)), false).is_some(),
            "a first attack in Prepare under the line waits"
        );
        assert!(
            execute_held(&read(true, true, Some(0.41)), true).is_none(),
            "an attack under way is not held by the phase"
        );
    }

    /// Campaign CAMP39 (record decision_record execute_held 06.01-07.14, 44 days on one group):
    /// the group's arrow executed, a re-plan drew its successor while the operation stood (back)
    /// in Prepare under a planner hold, and the successor was held every day. The arrow redrawn
    /// while the attack is under way executes, whatever the operation's phase and odds.
    #[test]
    fn an_arrow_redrawn_under_way_executes_while_its_operation_is_in_prepare() {
        let (p, mut w) = france_front();
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        plans
            .read
            .insert(p.group.clone(), read(true, false, Some(0.35)));
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "group:Army Group 3|front".into(),
            Sent {
                hour: 0,
                cause: "op_france:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
        w.groups[0].orders[0].executing = true;
        w.groups[0].orders[0].children[0].executing = true;
        // the core posts what the lane sends: its Pending answer starts the settle
        let posted = |ledger: &mut Ledger, orders: &[Order], hour| {
            let outs: Vec<super::super::core_draft::Outcome> = orders
                .iter()
                .map(|o| super::super::core_draft::Outcome {
                    id: o.id.clone(),
                    result: super::super::core_draft::OutcomeResult::Pending,
                })
                .collect();
            ledger.absorb_at(&outs, Some(hour));
        };
        let (orders, _) = simple_war(&plans, &w, &mut ledger, 4700);
        posted(&mut ledger, &orders, 4700);
        w.groups[0].orders[0].executing = false;
        w.groups[0].orders[0].children[0] = PlanOrder {
            id: 33,
            kind: "offensive".into(),
            divisions: 18,
            executing: false,
            states: vec![16],
            ..Default::default()
        };
        for day in 1..4 {
            let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4700 + day * DAY);
            posted(&mut ledger, &orders, 4700 + day * DAY);
            assert!(
                orders.iter().any(|o| o.args["execute"] == json!(true)),
                "day {day}: the redrawn arrow executes: {recs:?}"
            );
            assert!(
                !recs.iter().any(|r| r["kind"] == "execute_held"),
                "day {day}: no hold: {recs:?}"
            );
        }
        // a group whose attack never began still waits for its operation under the line
        let mut q = p.clone();
        q.op = "op_other".into();
        let mut plans = GroupPlans::of(std::slice::from_ref(&q));
        plans
            .read
            .insert(q.group.clone(), read(true, false, Some(0.35)));
        let (orders, _) = simple_war(&plans, &w, &mut ledger, 4700 + 5 * DAY);
        assert!(
            !orders.iter().any(|o| o.args["execute"] == json!(true)),
            "no first attack far under the line"
        );
    }
}

#[cfg(test)]
mod front_tests {
    /// The mobile army's effect row, once a game day: its divisions, the fast ones, how many stand
    /// in enemy-owned states, and whether that rose since its last row (UNKNOWN on the first).
    #[test]
    fn the_mobile_army_reports_each_day_whether_it_stands_and_advances_in_enemy_land() {
        use super::super::world::{Army, Div, Role, StateInfo};
        let mut w = World {
            player: Some("GER".into()),
            enemies: ["POL".to_string()].into_iter().collect(),
            ..Default::default()
        };
        for (s, o) in [(66, "GER"), (98, "POL"), (10, "POL")] {
            w.states.insert(
                s,
                StateInfo {
                    id: s,
                    owner: Some(o.into()),
                    ..Default::default()
                },
            );
        }
        let place = |w: &mut World, states: [u32; 3]| {
            w.divs = states
                .iter()
                .enumerate()
                .map(|(i, s)| Div {
                    id: format!("d{i}"),
                    army: Some("M".into()),
                    state: Some(*s),
                    read: true,
                    role: if i < 2 { Role::Armour } else { Role::Line },
                    ..Default::default()
                })
                .collect();
            w.armies = vec![Army {
                name: "M".into(),
                limit: 24,
                divs: vec![0, 1, 2],
                ..Default::default()
            }];
            w.army_index = [("M".to_string(), 0)].into_iter().collect();
        };
        place(&mut w, [66, 98, 66]);
        let mobile: BTreeSet<String> = ["M".to_string()].into_iter().collect();
        let mut ledger = Ledger::default();
        let r = mobile_effect(&w, &mut ledger, 10 * DAY, &mobile, &BTreeSet::new());
        assert_eq!(r[0]["in_enemy_owned"], json!(1));
        assert_eq!(r[0]["fast_in_enemy_owned"], json!(1));
        assert!(r[0]["advancing"].is_null() && !r[0]["unknown"].as_array().unwrap().is_empty());
        assert!(
            mobile_effect(&w, &mut ledger, 10 * DAY + 5, &mobile, &BTreeSet::new()).is_empty(),
            "one row a day"
        );
        place(&mut w, [98, 10, 98]);
        let r = mobile_effect(&w, &mut ledger, 11 * DAY, &mobile, &BTreeSet::new());
        assert_eq!(
            (r[0]["in_enemy_owned"].clone(), r[0]["advancing"].clone()),
            (json!(3), json!(true))
        );
        let r = mobile_effect(&w, &mut ledger, 12 * DAY, &mobile, &BTreeSet::new());
        assert_eq!(
            r[0]["advancing"],
            json!(false),
            "standing still is not advancing"
        );
        let gone: BTreeSet<String> = ["X".to_string()].into_iter().collect();
        assert_eq!(
            mobile_effect(&w, &mut ledger, 12 * DAY, &gone, &BTreeSet::new())[0]["read"],
            json!(false)
        );
    }

    use super::super::odds::{GroundRules, Odds};
    use super::super::world::{Army, Div, Group, PlanOrder};
    use super::*;

    /// Campaign game 5 on head 34585681, Poland: Army Group 1's root front read 21 of the group's
    /// divisions from war day 20 to 200 (DW groups 1#2) while the rest stood off it, free; one group
    /// front was sent on day 0 and none after.
    fn stripped(free_busy: bool) -> (GroupPlan, World, Ledger) {
        let p = GroupPlan {
            op: "op_poland".into(),
            group: "Army Group 1".into(),
            enemies: vec!["POL".into()],
            armies: ["Army 2".to_string()].into_iter().collect(),
            border: [5].into_iter().collect(),
            objective: Some(10),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let off = PlanOrder {
            id: 41,
            kind: "offensive".into(),
            divisions: 3,
            executing: true,
            states: vec![10],
            division_ids: (0..3).map(|i| format!("d{i}")).collect(),
            ..Default::default()
        };
        let mut w = World {
            player: Some("GER".into()),
            groups: vec![Group {
                name: p.group.clone(),
                armies: vec!["Army 2".into()],
                orders: vec![PlanOrder {
                    id: 40,
                    kind: "front".into(),
                    divisions: 3,
                    executing: true,
                    division_ids: (0..3).map(|i| format!("d{i}")).collect(),
                    states: vec![5],
                    provinces: vec![500],
                    children: vec![off],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        for i in 0..8 {
            w.divs.push(Div {
                id: format!("d{i}"),
                army: Some("Army 2".into()),
                plan_order: (i < 3).then_some(41),
                ..Default::default()
            });
        }
        w.armies.push(Army {
            name: "Army 2".into(),
            group: Some(p.group.clone()),
            divs: (0..8).collect(),
            executing: true,
            ..Default::default()
        });
        w.army_index.insert("Army 2".into(), 0);
        for (s, o) in [(5, "GER"), (10, "POL")] {
            w.states.insert(
                s,
                super::super::world::StateInfo {
                    id: s,
                    owner: Some(o.into()),
                    controller: Some(o.into()),
                    ..Default::default()
                },
            );
        }
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "group:Army Group 1|front".into(),
            Sent {
                hour: 0,
                cause: "op_poland:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
        if free_busy {
            for i in 3..8 {
                ledger.sent.insert(
                    format!("division:d{i}|move|state:7"),
                    Sent {
                        hour: 4790,
                        cause: "defend:guard:7".into(),
                        state: SentState::Pending,
                        order_id: "m".into(),
                    },
                );
            }
        }
        (p, w, ledger)
    }

    #[test]
    fn a_front_short_of_its_groups_free_divisions_is_manned_again_once_a_day() {
        let (p, w, mut ledger) = stripped(false);
        let plans = GroupPlans::of(std::slice::from_ref(&p));
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4800);
        assert!(
            orders
                .iter()
                .any(|o| o.args == json!({"army": "Army Group 1", "distribute": true})),
            "the group's divisions go over its fronts: {orders:?}"
        );
        let row = recs
            .iter()
            .find(|r| r["kind"] == "front_manning")
            .expect("one row");
        assert_eq!(
            (
                row["on_front"].clone(),
                row["free_off_front"].clone(),
                row["group_divisions"].clone()
            ),
            (json!(3), json!(5), json!(8))
        );
        let (again, _) = simple_war(&plans, &w, &mut ledger, 4806);
        assert!(
            !again.iter().any(|o| o.args["distribute"] == json!(true)),
            "not again within the day"
        );
        // divisions another hand ordered within the day are not free: no distribute for them
        let (p, w, mut ledger) = stripped(true);
        let (orders, _) = simple_war(
            &GroupPlans::of(std::slice::from_ref(&p)),
            &w,
            &mut ledger,
            4800,
        );
        assert!(
            !orders.iter().any(|o| o.args["distribute"] == json!(true)),
            "fresh orders of another hand stand"
        );
    }

    /// THE NEXT OBJECTIVE BEFORE THE CURRENT FALLS (a Polish war bed: the group's state objective
    /// fell on day 5 of the war and the group's next offensive came 5 days later): the hour the
    /// arrow's target reads no enemy division and our divisions stand in it, the next objective is
    /// chosen, the falling arrow removed and the next drawn, with a row naming the inputs. A
    /// defended target, or one whose count is not read, keeps its arrow.
    #[test]
    fn the_next_objective_is_ordered_before_the_current_one_falls() {
        let (p, mut w, mut ledger) = stripped(false);
        w.states.insert(
            11,
            super::super::world::StateInfo {
                id: 11,
                owner: Some("POL".into()),
                controller: Some("POL".into()),
                vp: 10.0,
                ..Default::default()
            },
        );
        let plans = GroupPlans::of(std::slice::from_ref(&p));
        let offensive_at = |orders: &[Order], st: u64| {
            orders
                .iter()
                .any(|o| o.tool == "hoi4_army_offensive" && o.args["state_id"] == json!(st))
        };
        // still defended, then not read: the arrow stands, nothing ahead
        for e in [Some(2.0), None] {
            let (mut w2, mut l2) = (w.clone(), ledger.clone());
            w2.states.get_mut(&10).unwrap().enemy_divs = e;
            let (orders, recs) = simple_war(&plans, &w2, &mut l2, 4800);
            assert!(
                !offensive_at(&orders, 11) && !recs.iter().any(|r| r["kind"] == "objective_ahead"),
                "{e:?}: {recs:?}"
            );
        }
        // no enemy division left but nobody of ours in it: not falling yet
        w.states.get_mut(&10).unwrap().enemy_divs = Some(0.0);
        let (mut w2, mut l2) = (w.clone(), ledger.clone());
        let (orders, recs) = simple_war(&plans, &w2, &mut l2, 4800);
        assert!(
            !offensive_at(&orders, 11) && !recs.iter().any(|r| r["kind"] == "objective_ahead"),
            "nobody inside: {recs:?}"
        );
        // our divisions stand in it and no enemy division is left: the next is ordered now
        w2.divs[0].state = Some(10);
        w = w2;
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4800);
        let row = recs
            .iter()
            .find(|r| r["kind"] == "objective_ahead")
            .expect("a row with the inputs");
        assert_eq!(
            (
                row["next"].clone(),
                row["falling"][0]["arrow"].clone(),
                row["falling"][0]["states"][0]["enemy_divisions"].clone()
            ),
            (json!(11), json!(41), json!(0.0))
        );
        assert!(
            orders
                .iter()
                .any(|o| o.args == json!({"army": "Army Group 1", "delete_order": 41})),
            "the falling arrow goes: {orders:?}"
        );
        assert!(
            offensive_at(&orders, 11),
            "the next arrow in the same pass: {orders:?}"
        );
    }

    /// A POCKET TASK ENDS, ITS DIVISIONS GO BACK THAT HOUR (a Polish war bed: 25 divisions held by
    /// close moves stood off the fronts while the daily distribute waited its day, then was
    /// starved): the hour the operation's pocket task lets them go the group distributes again,
    /// within the day, even over their close moves of the last hours; the hour after, the day's
    /// wait stands again.
    #[test]
    fn divisions_released_from_a_pocket_go_back_to_their_front_the_hour_the_task_ends() {
        let (p, w, mut ledger) = stripped(true);
        let plans = GroupPlans::of(std::slice::from_ref(&p));
        // d3..d7 held by the pocket's close moves (their moves sent at 4790): not free, no distribute
        let held: BTreeSet<String> = (3..8).map(|i| format!("d{i}")).collect();
        control::note_pocket_released(&mut ledger, &held, 4795);
        let (orders, _) = simple_war(&plans, &w, &mut ledger, 4795);
        assert!(
            !orders.iter().any(|o| o.args["distribute"] == json!(true)),
            "held by the pocket"
        );
        // a distribute of the day already went (an hour before the task ended)
        ledger.sent.insert(
            "group:Army Group 1|distribute".into(),
            Sent {
                hour: 4796,
                cause: format!("{}:front_manned", p.op),
                state: SentState::Pending,
                order_id: "x".into(),
            },
        );
        // the pocket task ends at 4800: released at once, the close moves notwithstanding
        control::note_pocket_released(&mut ledger, &BTreeSet::new(), 4800);
        assert_eq!(ledger.pocket_released.len(), 5);
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 4800);
        assert!(
            orders.iter().any(|o| o.args["distribute"] == json!(true)),
            "back on the front the hour the task ended: {recs:?}"
        );
        let row = recs
            .iter()
            .find(|r| r["kind"] == "front_manning")
            .expect("a row");
        assert_eq!(row["pocket_released"].as_array().map(Vec::len), Some(5));
        assert_eq!(row["last_distribute"], json!(4796));
        // nothing new released: the day's wait holds again
        control::note_pocket_released(&mut ledger, &BTreeSet::new(), 4801);
        let (again, _) = simple_war(&plans, &w, &mut ledger, 4801);
        assert!(
            !again.iter().any(|o| o.args["distribute"] == json!(true)),
            "one distribute per release"
        );
    }

    /// Campaign game 5, Army Group 2 (GA:405): a group front on one province (state 74), the
    /// group offensive at state 88 answered NotApplied (no_order: no way from this root's front to
    /// the objective); the same objective was never sent again and the group stood 190 days.
    #[test]
    fn an_offensive_the_game_finds_no_way_to_goes_to_the_state_facing_the_front_then_the_front_is_redrawn(
    ) {
        let p = GroupPlan {
            op: "op_poland".into(),
            group: "Army Group 2".into(),
            enemies: vec!["POL".into()],
            armies: BTreeSet::new(),
            border: [74].into_iter().collect(),
            objective: Some(88),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let mut w = World {
            player: Some("GER".into()),
            groups: vec![Group {
                name: p.group.clone(),
                orders: vec![PlanOrder {
                    id: 6,
                    kind: "front".into(),
                    divisions: 25,
                    states: vec![74],
                    provinces: vec![3583],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        for (s, o) in [(74, "GER"), (88, "POL"), (7, "POL")] {
            w.states.insert(
                s,
                super::super::world::StateInfo {
                    id: s,
                    owner: Some(o.into()),
                    controller: Some(o.into()),
                    ..Default::default()
                },
            );
        }
        w.touch.insert(7, [74].into_iter().collect());
        let plans = GroupPlans::of(std::slice::from_ref(&p));
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "group:Army Group 2|front".into(),
            Sent {
                hour: 0,
                cause: "op_poland:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
        ledger.sent.insert(
            "group:Army Group 2|offensive".into(),
            Sent {
                hour: 100,
                cause: "op_poland:offensive:88".into(),
                state: SentState::Refused("not_applied".into()),
                order_id: "o".into(),
            },
        );
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 110);
        assert_eq!(
            ledger
                .objective_out
                .get("Army Group 2")
                .and_then(|o| o.get(&88))
                .map(String::as_str),
            Some("no_way:not_applied"),
            "{recs:?}"
        );
        let off = orders
            .iter()
            .find(|o| o.tool == "hoi4_army_offensive")
            .expect("a new offensive");
        assert_eq!(off.args["state_id"], json!(7), "the state facing the front");
        // that one refused too (the game's answer takes it out): nothing facing is left: the
        // orders are cleared once, then a fault row
        ledger.sent.insert(
            "group:Army Group 2|offensive".into(),
            Sent {
                hour: 115,
                cause: "op_poland:offensive:7".into(),
                state: SentState::Refused("not_applied".into()),
                order_id: "o".into(),
            },
        );
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 120);
        assert!(
            orders.iter().any(|o| o.args["clear_orders"] == json!(true)),
            "{recs:?}"
        );
        assert!(recs.iter().any(|r| r["kind"] == "group_front_redrawn"));
        ledger.sent.insert(
            "group:Army Group 2|offensive".into(),
            Sent {
                hour: 125,
                cause: "op_poland:offensive:7".into(),
                state: SentState::Refused("not_applied".into()),
                order_id: "o".into(),
            },
        );
        ledger
            .objective_out
            .entry("Army Group 2".into())
            .or_default()
            .insert(88, "no_way:not_applied".into());
        ledger
            .objective_out
            .entry("Army Group 2".into())
            .or_default()
            .insert(7, "no_way:not_applied".into());
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, 150);
        assert!(
            !orders.iter().any(|o| o.args["clear_orders"] == json!(true)),
            "cleared once only"
        );
        assert!(recs.iter().any(|r| r["fault"] == "group_front_no_way"));
    }

    /// ATTACKS ARE ARMY-LEVEL ("Attack width"): each attacking army its own front
    /// and arrow on the stretch the assessment says to attack; the army-group front only holds.
    /// The recorded Polish bed, 1939.09.04: Army Group 1's root front 4 over states 67, 762, 86,
    /// 66, 63 held 39 divisions on ONE group arrow at state 98 (own-army arrows: one army, 15
    /// divisions); divisions in battle 19, 11 four days later. The western bed (1940.06.23): 183
    /// divisions on group arrows, 22 on an own army's, 43 in battle. Here the group's plan may
    /// draw and keep its front, never an offensive of its own: the attack goes by its armies
    /// (lines::draw, the emit guard letting an attacking army's own front, offensive and execute
    /// pass). Until an army's own offensive reads with divisions the group's offensive stands.
    #[test]
    fn a_group_plan_only_holds_and_never_sends_an_offensive_of_its_own() {
        let p = GroupPlan {
            op: "op_poland".into(),
            group: "Army Group 1".into(),
            enemies: vec!["POL".into()],
            armies: ["Army 3".to_string(), "Army 7".to_string()]
                .into_iter()
                .collect(),
            border: [67, 762, 86, 66, 63, 74].into_iter().collect(),
            objective: Some(98),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let mut w = World {
            player: Some("GER".into()),
            groups: vec![Group {
                name: p.group.clone(),
                armies: vec!["Army 3".into(), "Army 7".into()],
                orders: vec![
                    PlanOrder {
                        id: 4,
                        kind: "front".into(),
                        divisions: 39,
                        executing: true,
                        states: vec![67, 762, 86, 66, 63],
                        provinces: vec![3001, 3002, 3003, 3004, 3005],
                        ..Default::default()
                    },
                    PlanOrder {
                        id: 3,
                        kind: "front".into(),
                        divisions: 4,
                        executing: true,
                        states: vec![74],
                        provinces: vec![3583],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        for (s, o) in [
            (67, "GER"),
            (762, "GER"),
            (86, "GER"),
            (66, "GER"),
            (63, "GER"),
            (74, "GER"),
            (72, "POL"),
            (85, "POL"),
            (87, "POL"),
            (97, "POL"),
            (98, "POL"),
        ] {
            w.states.insert(
                s,
                super::super::world::StateInfo {
                    id: s,
                    owner: Some(o.into()),
                    controller: Some(o.into()),
                    ..Default::default()
                },
            );
        }
        for (e, own) in [(72, 67), (85, 66), (87, 86), (97, 74)] {
            w.touch.insert(e, [own].into_iter().collect());
        }
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        plans.mobile.insert("Army 3".into());
        let run = |w: &World| -> (Vec<Order>, Vec<Value>) {
            let mut ledger = Ledger::default();
            ledger.sent.insert(
                "group:Army Group 1|front".into(),
                Sent {
                    hour: 0,
                    cause: "op_poland:group_front".into(),
                    state: SentState::Applied,
                    order_id: "f".into(),
                },
            );
            let (mut all, mut rows) = (Vec::new(), Vec::new());
            for h in [110, 111, 112, 110 + DAY] {
                let (orders, r) = simple_war(&plans, w, &mut ledger, h);
                all.extend(orders);
                rows.extend(r);
            }
            (all, rows)
        };
        let group_off = |all: &[Order]| {
            all.iter()
                .filter(|o| {
                    o.tool == "hoi4_army_offensive" && o.args["army"] == json!("Army Group 1")
                })
                .count()
        };
        // no army of the group attacks on its own yet: the group's offensive stands (never nobody attacking)
        assert!(
            group_off(&run(&w).0) > 0,
            "before the army's own attack reads, the group attacks"
        );
        // the mobile army's own offensive reads with divisions: the group only holds
        w.armies.push(super::super::world::Army {
            name: "Army 3".into(),
            group: Some(p.group.clone()),
            limit: 24,
            orders: vec![PlanOrder {
                id: 9,
                kind: "front".into(),
                divisions: 15,
                states: vec![86],
                children: vec![PlanOrder {
                    id: 10,
                    kind: "offensive".into(),
                    divisions: 15,
                    states: vec![98],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
        w.army_index.insert("Army 3".into(), 0);
        let (all, rows) = run(&w);
        assert_eq!(
            group_off(&all),
            0,
            "the group holds; its army attacks on its own front and arrow"
        );
        let row = rows
            .iter()
            .find(|r| r["kind"] == "group_holds")
            .expect("a group_holds row");
        assert_eq!(row["attacking_army"], json!("Army 3"));
        assert_eq!(row["own_arrow_divisions"], json!(15));
    }

    /// a read whose odds come from a force ratio (p from the rules, as the front model's are)
    fn read(ratio: Option<f64>, planning: f64, supply: Option<f64>) -> WarRead {
        let rules = GroundRules::vanilla();
        let odds = ratio.map(|r| {
            (
                super::super::odds::at_planning(
                    &Odds {
                        p: 0.0,
                        ratio: r,
                        route: "closed_form",
                    },
                    0.0,
                    0.0,
                    &rules,
                ),
                planning,
            )
        });
        WarRead {
            prepare: false,
            computed: false,
            odds,
            attack_line: 0.65,
            rules,
            min_supply: 0.5,
            supply,
        }
    }

    /// Campaign game 5: 18 re-plans in the Polish war, 16 successors without divisions, planning
    /// 0.012-0.026 all war (CD:42-210): a re-plan goes only when it is worth its planning loss.
    #[test]
    fn a_stall_is_re_planned_only_when_the_redrawn_arrow_still_clears_the_line() {
        assert_eq!(
            replan_declined(None, true, false).map(|x| x.0),
            Some("front_short")
        );
        assert_eq!(
            replan_declined(Some(&read(Some(9.0), 0.3, Some(0.2))), false, false).map(|x| x.0),
            Some("supply")
        );
        // a ratio whose odds clear the line only with the planning held
        let mut r = 1.0;
        let held = loop {
            let x = read(Some(r), 0.5, Some(0.9));
            let (now, after) = x.odds_now_and_redrawn().expect("read");
            if now >= 0.65 && after < 0.65 {
                break x;
            }
            r += 0.05;
            assert!(r < 50.0, "no such ratio");
        };
        assert_eq!(
            replan_declined(Some(&held), false, false).map(|x| x.0),
            Some("planning_loss")
        );
        assert_eq!(
            replan_declined(Some(&read(Some(50.0), 0.0, None)), false, false),
            None,
            "no planning to lose and the line cleared: re-plan"
        );
        assert_eq!(
            replan_declined(Some(&read(None, 0.0, None)), false, false),
            None,
            "nothing read, first time: as before"
        );
        assert_eq!(
            replan_declined(Some(&read(None, 0.0, None)), false, true).map(|x| x.0),
            Some("unread_after_unmanned")
        );
    }

    /// Campaign game 6 (head fbcd34ad, DR:3454, 3958, 5460): Army Group 1's 71-division arrow
    /// stood at progress 0 of 1 for 45 days, its re-plan declined planning_loss at odds now 0.41
    /// and 0.57 under the line 0.65. An arrow under the line NOW is replaced; one whose odds now
    /// clear the line (0.72) and whose redrawn odds would not (0.62) keeps its planning.
    #[test]
    fn a_stalled_arrow_under_the_line_now_is_re_planned_game_6() {
        // the ratio whose odds at the row's planning read the row's odds now
        let at = |want: f64, planning: f64| -> WarRead {
            let mut r = 0.2;
            loop {
                let x = read(Some(r), planning, Some(0.98));
                if x.odds_now_and_redrawn().expect("read").0 >= want {
                    return x;
                }
                r += 0.002;
                assert!(r < 50.0, "no ratio reads {want}");
            }
        };
        let r3454 = at(0.4095, 0.068);
        assert_eq!(
            replan_declined(Some(&r3454), false, false),
            None,
            "odds now 0.41 under the line 0.65: re-planned"
        );
        let r5460 = at(0.5719, 0.0717);
        assert_eq!(
            replan_declined(Some(&r5460), false, false),
            None,
            "odds now 0.57 under the line 0.65: re-planned"
        );
        let r3958 = at(0.7159, 0.073);
        let (now, after) = r3958.odds_now_and_redrawn().unwrap();
        if after < 0.65 {
            assert_eq!(
                replan_declined(Some(&r3958), false, false).map(|x| x.0),
                Some("planning_loss"),
                "now {now:.2} clears, redrawn {after:.2} would not: kept"
            );
        }
    }
}

#[cfg(test)]
mod force_tests {
    use super::super::odds::{GroundRules, Odds};
    use super::super::world::{Army, Div, Group, PlanOrder, StateInfo};
    use super::*;

    const G: &str = "Army Group 2";
    const H: GameHour = 9000;

    /// The worst war of four (Warsaw attacked by 2-4 of 19-22 divisions while a front without an
    /// offensive held 16): root 40 carries the objective's arrow 41 (4 divisions) into enemy state
    /// 10; root 50 faces the enemy on a line of 3 provinces with 16 divisions and no offensive;
    /// one division of the group stands on no root. `successor`: a re-plan's arrow 42 into state
    /// 11 with no division beside the stalled 41.
    fn warsaw(successor: bool) -> (GroupPlan, World) {
        let p = GroupPlan {
            op: "op_pol".into(),
            group: G.into(),
            enemies: vec!["POL".into()],
            armies: ["Army 1".to_string()].into_iter().collect(),
            border: [20, 21].into_iter().collect(),
            objective: Some(10),
            deadline: Some(H + 10 * DAY),
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        };
        let ids = |pre: &str, n: u32| (1..=n).map(|i| format!("{pre}{i:02}")).collect::<Vec<_>>();
        let mut arrows = vec![PlanOrder {
            id: 41,
            kind: "offensive".into(),
            divisions: 4,
            executing: true,
            states: vec![10],
            division_ids: ids("d", 4),
            ..Default::default()
        }];
        if successor {
            arrows.push(PlanOrder {
                id: 42,
                kind: "offensive".into(),
                divisions: 0,
                executing: true,
                states: vec![11],
                ..Default::default()
            });
        }
        let r40 = PlanOrder {
            id: 40,
            kind: "front".into(),
            divisions: 4,
            executing: true,
            states: vec![20],
            provinces: vec![100, 101],
            division_ids: ids("d", 4),
            children: arrows,
            ..Default::default()
        };
        let r50 = PlanOrder {
            id: 50,
            kind: "front".into(),
            divisions: 16,
            executing: true,
            states: vec![21],
            provinces: vec![200, 201, 202],
            division_ids: ids("e", 16),
            ..Default::default()
        };
        let mut w = World {
            player: Some("GER".into()),
            groups: vec![Group {
                name: G.into(),
                orders: vec![r40, r50],
                ..Default::default()
            }],
            ..Default::default()
        };
        for (s, o) in [(10, "POL"), (11, "POL"), (20, "GER"), (21, "GER")] {
            w.states.insert(
                s,
                StateInfo {
                    id: s,
                    owner: Some(o.into()),
                    controller: Some(o.into()),
                    ..Default::default()
                },
            );
        }
        let mut army = Army {
            name: "Army 1".into(),
            group: Some(G.into()),
            ..Default::default()
        };
        for id in ids("d", 4)
            .into_iter()
            .chain(ids("e", 16))
            .chain(["f01".to_string()])
        {
            w.div_index.insert(id.clone(), w.divs.len());
            army.divs.push(w.divs.len());
            w.divs.push(Div {
                id,
                army: Some("Army 1".into()),
                org: 1.0,
                strength: 1.0,
                supply: 1.0,
                ..Default::default()
            });
        }
        w.army_index.insert("Army 1".into(), 0);
        w.armies.push(army);
        w.surrender.insert("POL".into(), (0.3, 0.8));
        (p, w)
    }

    fn war(supply: Option<f64>) -> WarRead {
        WarRead {
            prepare: false,
            computed: false,
            odds: Some((
                Odds {
                    p: 0.7,
                    ratio: 1.5,
                    route: "closed_form",
                },
                0.1,
            )),
            attack_line: 0.65,
            rules: GroundRules::vanilla(),
            min_supply: 0.5,
            supply,
        }
    }

    /// A whole day executing, the line where it stood and no surrender progress: a stall.
    fn stalled_day(p: &GroupPlan, w: &World, ledger: &mut Ledger) {
        let line: BTreeSet<super::super::world::ProvId> = w.groups[0]
            .orders
            .iter()
            .flat_map(|o| o.provinces.iter().copied())
            .collect();
        ledger.attack_day.insert(
            p.group.clone(),
            control::AttackDay {
                start: H - DAY,
                executing_hours: 23,
                read_hours: 23,
                surrender: Some(0.3),
                line,
                ..Default::default()
            },
        );
        ledger.group_objective.insert(p.group.clone(), 10);
        ledger.sent.insert(
            format!("group:{G}|front"),
            Sent {
                hour: 0,
                cause: "op_pol:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
    }

    /// A STALL WITH DIVISIONS OF THE GROUP OFF ITS OFFENSIVE ADDS FORCE AND KEEPS THE OBJECTIVE:
    /// the free division and root 50's beyond one per line province go onto arrow 41; no re-plan
    /// starts, the objective stands, and the row carries the inputs.
    #[test]
    fn a_stall_with_unengaged_group_divisions_adds_force_and_keeps_the_objective() {
        let (p, w) = warsaw(false);
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        plans.read.insert(G.into(), war(Some(0.9)));
        let mut ledger = Ledger::default();
        stalled_day(&p, &w, &mut ledger);
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, H);
        assert!(
            recs.iter().any(|r| r["fault"] == "attack_stalled"),
            "the day is a stall: {recs:?}"
        );
        let a = orders
            .iter()
            .find(|o| o.args.get("assign").is_some())
            .expect("force goes onto the arrow");
        assert_eq!(a.args["assign"]["order"], 41);
        let sent: Vec<&str> = a.args["assign"]["divisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            sent.len(),
            14,
            "13 of root 50's 16 (3 keep its line) and the free one: {sent:?}"
        );
        assert!(sent.contains(&"f01") && !sent.iter().any(|d| d.starts_with('d')));
        assert!(
            !ledger.replan.contains_key(G),
            "no re-plan while force can go"
        );
        assert_eq!(ledger.group_objective.get(G), Some(&10));
        let row = recs
            .iter()
            .find(|r| r["kind"] == "stall_force")
            .expect("row");
        assert_eq!(
            (
                row["chosen"].as_str(),
                row["pool"].as_u64(),
                row["supply"].as_f64()
            ),
            (Some("assign"), Some(14), Some(0.9))
        );
        assert!(recs
            .iter()
            .any(|r| r["kind"] == "replan_declined" && r["cause"] == "force_first"));
        assert_eq!(
            ledger
                .gate
                .get(&format!("stall_force:{G}"))
                .map(|g| (g.1, g.2)),
            Some((0, 14)),
            "the recovery reads: no redraw"
        );
    }

    /// ONE STALL ANSWER PER DIVISION: a fast division, a division of the mobile army and one the
    /// operation's stall answer rotates out are the closing arm's: the force read never assigns
    /// them, its row counts them; every other division off the offensive still goes.
    #[test]
    fn the_force_read_never_takes_a_division_the_closing_arm_owns() {
        let (p, mut w) = warsaw(false);
        let fast = w.div_index["f01"];
        w.divs[fast].fast = true;
        // a second army of the group: the mobile army, its one division free of every root
        let mut mob = Army {
            name: "Army 3".into(),
            group: Some(G.into()),
            ..Default::default()
        };
        w.div_index.insert("m01".into(), w.divs.len());
        mob.divs.push(w.divs.len());
        w.divs.push(Div {
            id: "m01".into(),
            army: Some("Army 3".into()),
            org: 1.0,
            strength: 1.0,
            supply: 1.0,
            ..Default::default()
        });
        w.army_index.insert("Army 3".into(), 1);
        w.armies.push(mob);
        let mut p = p;
        p.armies.insert("Army 3".into());
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        plans.read.insert(G.into(), war(Some(0.9)));
        plans.mobile.insert("Army 3".into());
        plans.stall_held.insert("e16".into());
        let arm = closing_arm_owned(&w, &plans);
        assert!(
            ["f01", "m01", "e16"].iter().all(|d| arm.contains(*d)) && !arm.contains("e15"),
            "{arm:?}"
        );
        let mut ledger = Ledger::default();
        stalled_day(&p, &w, &mut ledger);
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, H);
        let a = orders
            .iter()
            .find(|o| o.args.get("assign").is_some())
            .expect("the rest of the force goes");
        let sent: Vec<&str> = a.args["assign"]["divisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            !sent.iter().any(|d| ["f01", "m01", "e16"].contains(d)),
            "no division gets an order from both: {sent:?}"
        );
        assert_eq!(
            sent.len(),
            12,
            "root 50's 16 less 3 for its line less the rotated one: {sent:?}"
        );
        let row = recs
            .iter()
            .find(|r| r["kind"] == "stall_force")
            .expect("row");
        assert_eq!(row["arm_owns"], 3, "{row}");
    }

    /// Supply under the line, or no division left off the offensive, lets the objective go;
    /// supply not read holds both the force and the redraw.
    #[test]
    fn force_cannot_reach_only_when_the_read_says_so() {
        let (p, w) = warsaw(false);
        let l = Ledger::default();
        let f = force_read(
            &w,
            &p,
            &l,
            H,
            Some(&war(Some(0.3))),
            None,
            Some(10.0),
            None,
            &BTreeSet::new(),
        );
        assert!(f.redraw_allowed() && f.cannot == Some("supply"));
        let f = force_read(
            &w,
            &p,
            &l,
            H,
            Some(&war(None)),
            None,
            Some(10.0),
            None,
            &BTreeSet::new(),
        );
        assert!(!f.redraw_allowed() && f.cannot == Some("supply_unknown"));
        // the pace sets the force: 4 on the arrow at 30 days to capitulation of 10 left want 8 more
        let f = force_read(
            &w,
            &p,
            &l,
            H,
            Some(&war(Some(0.9))),
            Some(30.0),
            Some(10.0),
            None,
            &BTreeSet::new(),
        );
        assert_eq!((f.want, f.sent().len(), f.cannot), (Some(8), 8, None));
        let (p2, mut w2) = warsaw(false);
        w2.groups[0].orders[1].division_ids.truncate(3);
        w2.groups[0].orders[1].divisions = 3;
        let divs = w2.divs.clone();
        w2.armies[0]
            .divs
            .retain(|i| divs[*i].id.starts_with('d') || divs[*i].id.as_str() <= "e03");
        let f = force_read(
            &w2,
            &p2,
            &l,
            H,
            Some(&war(Some(0.9))),
            None,
            Some(10.0),
            None,
            &BTreeSet::new(),
        );
        assert!(
            f.redraw_allowed() && f.cannot == Some("no_divisions_left"),
            "{f:?}"
        );
    }

    /// A RE-PLAN NEVER LEAVES ITS ARROW EMPTY: the successor standing with 0 divisions gets the
    /// stalled arrow's divisions and those off every offensive before the stalled one is removed.
    #[test]
    fn a_redraw_never_yields_an_arrow_with_no_divisions() {
        let (p, w) = warsaw(true);
        let mut plans = GroupPlans::of(std::slice::from_ref(&p));
        plans.read.insert(G.into(), war(Some(0.9)));
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            format!("group:{G}|front"),
            Sent {
                hour: 0,
                cause: "op_pol:group_front".into(),
                state: SentState::Applied,
                order_id: "f".into(),
            },
        );
        ledger.replan.insert(
            G.into(),
            control::Replan {
                hour: H - 2,
                n: 1,
                stalled: vec![41],
                stalled_states: [10].into_iter().collect(),
            },
        );
        let (orders, recs) = simple_war(&plans, &w, &mut ledger, H);
        let a = orders
            .iter()
            .find(|o| o.args.get("assign").is_some())
            .unwrap_or_else(|| panic!("the successor is manned: {recs:?}"));
        assert_eq!(a.args["assign"]["order"], 42);
        let sent: Vec<&str> = a.args["assign"]["divisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            ["d01", "d02", "d03", "d04", "f01"]
                .iter()
                .all(|d| sent.contains(d)),
            "{sent:?}"
        );
        assert!(recs
            .iter()
            .any(|r| r["kind"] == "successor_manned" && r["successor"] == 42));
    }
}

#[cfg(test)]
mod army_arrow_tests {
    /// The armour's spearhead: a mobile army of a broad advance goes narrow through its stretch
    /// with the best attack odds; an infantry army, a single stretch or another role stays as is.
    #[test]
    fn the_mobile_army_of_a_broad_advance_goes_narrow_through_the_weakest_stretch() {
        let keys = vec![
            "10:POL".to_string(),
            "11:POL".to_string(),
            "12:POL".to_string(),
        ];
        let p = |k: &str| match k {
            "11:POL" => 0.7,
            "12:POL" => 0.4,
            _ => 0.3,
        };
        assert_eq!(
            spearhead_stretch(Role::Broad, true, &keys, &p),
            Some("11:POL".to_string())
        );
        assert_eq!(
            spearhead_stretch(Role::Broad, false, &keys, &p),
            None,
            "infantry stays broad"
        );
        assert_eq!(spearhead_stretch(Role::Arm, true, &keys, &p), None);
        assert_eq!(spearhead_stretch(Role::Broad, true, &keys[..1], &p), None);
    }

    use super::super::alloc::Allocation;
    use super::super::front::Segment;
    use super::super::odds::{GroundRules, Odds};
    use super::super::world::{Prov, StateInfo};
    use super::*;

    fn seg(key: &str, own: StateId, enemy: &[StateId], p: f64, ratio: f64) -> Segment {
        let base = FrontModel::build(
            &super::super::synth::line(2, 10, 3.0),
            &Default::default(),
            &Default::default(),
            &GroundRules::vanilla(),
        );
        let mut g = base.segments[0].clone();
        g.key = key.into();
        g.own_state = own;
        g.tag = "POL".into();
        g.relation = Relation::War;
        g.enemy_states = enemy.to_vec();
        g.attack = Odds {
            p,
            ratio,
            route: "test",
        };
        g
    }

    /// A map: enemy states (id, victory points, x, movement cost, forts), neighbours, our player.
    fn world(states: &[(StateId, f64, f64, f64, f64)], adj: &[(StateId, StateId)]) -> World {
        let mut w = World {
            player: Some("GER".into()),
            ..Default::default()
        };
        for (i, (id, vp, x, cost, forts)) in states.iter().enumerate() {
            w.states.insert(
                *id,
                StateInfo {
                    id: *id,
                    owner: Some("POL".into()),
                    controller: Some("POL".into()),
                    vp: *vp,
                    ..Default::default()
                },
            );
            w.state_centre.insert(*id, (*x, 0.0));
            let pid = 1000 + i as u32;
            w.provs.insert(
                pid,
                Prov {
                    id: pid,
                    state: *id,
                    movement_cost: Some(*cost),
                    forts: *forts,
                    ..Default::default()
                },
            );
        }
        for (a, b) in adj {
            w.adj.entry(*a).or_default().insert(*b);
            w.adj.entry(*b).or_default().insert(*a);
        }
        w
    }

    fn best(
        w: &World,
        segs: &[&Segment],
        reach: usize,
        meet: Option<(f64, f64)>,
    ) -> (StateId, Vec<ArrowCand>) {
        let none = BTreeSet::new();
        let enemies = vec!["POL".to_string()];
        let ask = ArrowAsk {
            segs,
            reach,
            enemies: &enemies,
            meet,
            neck: &none,
            pocket: &none,
            days_per_stretch: 7.0,
        };
        let mut c = arrow_cands(w, &GroundRules::vanilla(), &ask);
        c.sort_by(|a, b| b.score.total_cmp(&a.score));
        (c[0].state, c)
    }

    /// A WEAK STRETCH BEATS THE MOST POINTS (the audit: every arrow went to victory points over
    /// distance): the state of most points lies behind forts and bad ground at poor odds; the
    /// arrow goes through the weak stretch, and with the reach to carry it, deep to the state
    /// of most value behind it. Each candidate carries its odds, ground, forts and days.
    #[test]
    fn the_arrow_goes_through_the_weak_stretch_not_to_the_most_points() {
        // 1: open plains at good odds (6 points); 2: forts and hills at poor odds (10 points);
        // 3: behind 1 (20 points)
        let w = world(
            &[
                (1, 6.0, 0.0, 1.0, 0.0),
                (2, 10.0, 50.0, 1.5, 3.0),
                (3, 20.0, 0.0, 1.0, 0.0),
            ],
            &[(1, 3), (1, 2)],
        );
        let weak = seg("10:POL", 10, &[1], 0.8, 2.0);
        let strong = seg("11:POL", 11, &[2], 0.4, 1.0);
        let (obj, c) = best(&w, &[&weak, &strong], 1, None);
        assert_eq!(obj, 1, "the first row's weak stretch, not the forts: {c:?}");
        let two = c.iter().find(|x| x.state == 2).unwrap();
        assert_eq!(two.forts, 3.0);
        assert_eq!(two.ground, Some(1.5));
        assert!(
            two.days > c.iter().find(|x| x.state == 1).unwrap().days * 2.0,
            "forts and ground slow it: {c:?}"
        );
        // with a second row the arrow carries: the deep state of most value through the weak stretch
        let (obj, c) = best(&w, &[&weak, &strong], 2, None);
        assert_eq!(obj, 3, "{c:?}");
        let three = c.iter().find(|x| x.state == 3).unwrap();
        assert_eq!(three.row, 1);
        assert!(
            (three.chance - 0.64).abs() < 1e-9,
            "two rows at p 0.8: {three:?}"
        );
        assert!(
            (three.value - 26.0 / 36.0).abs() < 1e-9,
            "the points on the way over the enemy's: {three:?}"
        );
        let row = three.row_json();
        for k in [
            "p",
            "chance",
            "value",
            "days",
            "forts",
            "ground",
            "score",
            "states_per_day",
        ] {
            assert!(!row[k].is_null(), "{k} in the decision row: {row}");
        }
    }

    /// A UNIFORM FRONT: equal odds and ground everywhere; the points decide, nearer first.
    #[test]
    fn on_a_uniform_front_the_points_decide() {
        let w = world(
            &[(1, 2.0, 0.0, 1.0, 0.0), (2, 8.0, 50.0, 1.0, 0.0)],
            &[(1, 2)],
        );
        let a = seg("10:POL", 10, &[1], 0.6, 1.0);
        let b = seg("11:POL", 11, &[2], 0.6, 1.0);
        let (obj, c) = best(&w, &[&a, &b], 1, None);
        assert_eq!(obj, 2, "{c:?}");
        // an unread ground counts as the slowest read, never as open plains
        let mut w2 = w.clone();
        for p in w2.provs.values_mut() {
            if p.state == 2 {
                p.movement_cost = None;
            }
            if p.state == 1 {
                p.movement_cost = Some(2.0);
            }
        }
        let (_, c) = best(&w2, &[&a, &b], 1, None);
        let two = c.iter().find(|x| x.state == 2).unwrap();
        assert_eq!(two.ground, None);
        assert!(
            (two.days - c.iter().find(|x| x.state == 1).unwrap().days).abs() < 1e-9,
            "UNKNOWN ground counted as the slowest: {c:?}"
        );
    }

    /// A SALIENT CUT AT ITS NECK: a pocket's arm aims at the meeting place behind the pocketed
    /// stretch, not at the points away from it.
    #[test]
    fn a_pockets_arm_converges_behind_the_pocket() {
        // 5 lies behind the salient (near the meeting place at x 100), 6 off to the side with points
        let w = world(
            &[
                (1, 0.0, 60.0, 1.0, 0.0),
                (5, 0.0, 100.0, 1.0, 0.0),
                (6, 30.0, -100.0, 1.0, 0.0),
            ],
            &[(1, 5), (1, 6)],
        );
        let arm = seg("10:POL", 10, &[1], 0.7, 2.0);
        let (obj, c) = best(&w, &[&arm], 2, Some((100.0, 0.0)));
        assert_eq!(obj, 5, "{c:?}");
        let (obj, _) = best(&w, &[&arm], 2, None);
        assert_eq!(obj, 6, "without a pocket the points decide");
    }

    /// THE SHAPE DECIDES THE ROLES: read from the allocation's decision row (never recomputed).
    #[test]
    fn the_chosen_shape_gives_each_army_its_role_and_depth() {
        let mut al = Allocation {
            armour_axis: Some("10:POL".into()),
            ..Default::default()
        };
        al.decisions.push(json!({"kind": "operation_shape", "tag": "POL", "shape": "spearhead", "attack": [["10:POL", 4, 12], ["11:POL", 3, 2]], "pocketed": [],
            "candidates": [{"shape": "spearhead", "stretches": [["10:POL", 4, 12, 6, 5, 0.1], ["11:POL", 3, 2, 6, 4, 0.1]]}, {"shape": "broad", "stretches": [["10:POL", 4, 1, 9, 5, 0.1]]}]}));
        let s = shape_read(Some(&al), &["POL".into()]).expect("a shape row");
        assert_eq!(s.shape, "spearhead");
        assert_eq!(s.attack.get("10:POL"), Some(&(12, Some(6))));
        assert_eq!(s.main.as_deref(), Some("10:POL"));
        assert!(shape_read(Some(&al), &["FRA".into()]).is_none());
        let keys = |k: &[&str]| {
            k.iter()
                .map(|x| x.to_string())
                .collect::<BTreeSet<String>>()
        };
        // the breaker: through its stretch, two rows deeper (12 extra over 6 the stretch fits)
        let (r, from, extra, unk) =
            army_role(Some(&s), &keys(&["10:POL", "12:POL"]), Some("10:POL"));
        assert_eq!(
            (r, from, extra, unk),
            (Role::Breakthrough, vec!["10:POL".to_string()], 2, None)
        );
        // infantry on the other attacked stretch: the shoulder; off the attacked stretches: pins
        assert_eq!(
            army_role(Some(&s), &keys(&["11:POL"]), Some("10:POL")).0,
            Role::Shoulder
        );
        assert_eq!(
            army_role(Some(&s), &keys(&["12:POL"]), Some("10:POL")).0,
            Role::Pin
        );
        // no shape row: UNKNOWN, named, the first row only
        let (r, _, extra, unk) = army_role(None, &keys(&["10:POL"]), None);
        assert_eq!((r, extra), (Role::Pin, 0));
        assert!(unk.is_some_and(|u| u.starts_with("UNKNOWN:shape")));
        // a pocket: both arms, the pocketed stretch pins; a broad advance: each on its own
        let pocket = ShapeRead {
            shape: "encirclement".into(),
            attack: [
                ("10:POL".to_string(), (6, Some(6))),
                ("12:POL".to_string(), (6, Some(6))),
            ]
            .into_iter()
            .collect(),
            pocketed: keys(&["11:POL"]),
            main: None,
        };
        assert_eq!(
            army_role(Some(&pocket), &keys(&["10:POL"]), None).0,
            Role::Arm
        );
        assert_eq!(army_role(Some(&pocket), &keys(&["10:POL"]), None).2, 1);
        assert_eq!(
            army_role(Some(&pocket), &keys(&["11:POL"]), None).0,
            Role::Pin
        );
        let broad = ShapeRead {
            shape: "broad".into(),
            attack: pocket.attack.clone(),
            ..Default::default()
        };
        assert_eq!(
            army_role(Some(&broad), &keys(&["12:POL"]), None).0,
            Role::Broad
        );
        let hold = ShapeRead {
            shape: "prepare".into(),
            ..broad.clone()
        };
        assert_eq!(
            army_role(Some(&hold), &keys(&["12:POL"]), None).0,
            Role::Pin
        );
    }

    /// The arrows of a replay, per army: (offensive orders, distinct objectives, roles seen)
    /// after (this build, open loop) against before (the recorded build's own orders).
    #[allow(clippy::type_complexity)]
    fn arrows_summary(
        hours: &[super::super::recorder::Hour],
    ) -> (
        BTreeMap<String, (usize, BTreeSet<i64>)>,
        BTreeMap<String, (usize, BTreeSet<i64>, BTreeSet<String>)>,
        Vec<Value>,
    ) {
        let mut before: BTreeMap<String, (usize, BTreeSet<i64>)> = BTreeMap::new();
        for h in hours {
            for o in h
                .orders
                .iter()
                .filter(|o| o["tool"] == "hoi4_army_offensive")
            {
                let e = before
                    .entry(o["args"]["army"].as_str().unwrap_or("?").to_string())
                    .or_default();
                e.0 += 1;
                e.1.extend(o["args"]["state_id"].as_i64());
            }
        }
        let (_, rp) = super::super::replay::run_hours("arrows", hours);
        let mut after: BTreeMap<String, (usize, BTreeSet<i64>, BTreeSet<String>)> = BTreeMap::new();
        for x in rp.sent.iter().filter(|x| x.tool == "hoi4_army_offensive") {
            let e = after
                .entry(x.args["army"].as_str().unwrap_or("?").to_string())
                .or_default();
            e.0 += 1;
            e.1.extend(x.args["state_id"].as_i64());
        }
        let arrows: Vec<Value> = rp
            .records
            .iter()
            .filter(|r| r["kind"] == "army_arrow")
            .cloned()
            .collect();
        for r in &arrows {
            if let Some(e) = after.get_mut(r["army"].as_str().unwrap_or("?")) {
                e.2.insert(format!(
                    "{}/{}",
                    r["shape"].as_str().unwrap_or("UNKNOWN"),
                    r["role"].as_str().unwrap_or("?")
                ));
            }
        }
        (before, after, arrows)
    }

    /// REPLAY: `ARROWS_REPLAY="<recorder dir>[;<dir>]"` with the test runner on
    /// `army_arrows_replay_from_the_environment -- --nocapture` prints per army the arrows before
    /// (recorded orders) and after (this build, open loop: decisions, not outcomes).
    #[test]
    fn army_arrows_replay_from_the_environment() {
        let Ok(dirs) = std::env::var("ARROWS_REPLAY") else {
            return;
        };
        for dir in dirs.split(';').filter(|d| !d.is_empty()) {
            let hours: Vec<_> = super::super::recorder::read_dir(std::path::Path::new(dir))
                .iter()
                .flat_map(|t| super::super::recorder::hours(t))
                .collect();
            let (before, after, arrows) = arrows_summary(&hours);
            println!(
                "ARROWS {dir} hours {} army_arrow rows {}",
                hours.len(),
                arrows.len()
            );
            for (a, (n, objs)) in &before {
                println!(
                    "ARROWS before {a}: offensives {n} objectives {}",
                    objs.len()
                );
            }
            for (a, (n, objs, roles)) in &after {
                println!(
                    "ARROWS after {a}: offensives {n} objectives {} {:?} roles {:?}",
                    objs.len(),
                    objs,
                    roles
                );
            }
            for r in &arrows {
                println!(
                    "ARROW {} {} {} {} stretch {} obj {} row {} reach {} days {} p {} unknown {}",
                    r["hour"],
                    r["army"],
                    r["shape"],
                    r["role"],
                    r["stretch"],
                    r["objective"],
                    r["row"],
                    r["reach"],
                    r["expected_days"],
                    r["chosen"]["p"],
                    r["unknown"]
                );
            }
        }
    }

    /// THE RECORDED POLISH WAR (three hours of the first mobile-army game): every arrow the lines
    /// send carries its decision row (army, shape role, stretch, objective, odds, ground, days,
    /// supply), its objective is the best-scored candidate it was given, and no army gets more
    /// than one arrow an hour.
    #[test]
    fn the_recorded_polish_hours_send_each_arrow_with_its_assessment() {
        let path = format!(
            "{}/src/exec_units/fixtures/war_mobile_army_in_a_cover_1939.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let hours = super::super::recorder::hours(&std::fs::read_to_string(path).unwrap());
        let (_, after, arrows) = arrows_summary(&hours);
        for r in &arrows {
            eprintln!("[arrow] {r}");
        }
        let lines: usize = after.values().map(|x| x.0).sum();
        assert!(
            arrows.len() <= lines,
            "no decision row without an arrow: {after:?}"
        );
        let mut per_hour: BTreeMap<(i64, String), usize> = BTreeMap::new();
        for r in &arrows {
            *per_hour
                .entry((
                    r["hour"].as_i64().unwrap(),
                    r["army"].as_str().unwrap().to_string(),
                ))
                .or_default() += 1;
            for k in [
                "army",
                "operation",
                "role",
                "stretch",
                "objective",
                "row",
                "reach",
                "supply",
                "unknown",
            ] {
                assert!(!r[k].is_null(), "{k} in {r}");
            }
            if !r["retake"].as_bool().unwrap() {
                assert_eq!(r["chosen"]["state"], r["objective"], "{r}");
                assert!(r["expected_days"].as_f64().is_some_and(|d| d > 0.0), "{r}");
                let rs = r["runner_up"]["score"].as_f64().unwrap_or(0.0);
                assert!(
                    r["chosen"]["score"].as_f64().unwrap() >= rs,
                    "the best-scored candidate: {r}"
                );
            }
        }
        assert!(per_hour.values().all(|n| *n == 1), "{per_hour:?}");
    }

    /// EACH ARROW AGAINST ITS EXPECTATION, once a day: on track within its days, overdue past
    /// them, taken in time once its objective is ours (then it leaves the count).
    #[test]
    fn each_arrow_is_checked_against_its_expected_days() {
        let mut w = world(&[(1, 2.0, 0.0, 1.0, 0.0), (2, 2.0, 10.0, 1.0, 0.0)], &[]);
        for (i, n) in ["Army 2", "Army 4"].into_iter().enumerate() {
            w.armies.push(super::super::world::Army {
                name: n.into(),
                ..Default::default()
            });
            w.army_index.insert(n.into(), i);
        }
        let mut ledger = Ledger::default();
        ledger
            .gate
            .insert("arrow:Army 2".into(), (0, (3 * DAY) as u32, 1));
        ledger
            .gate
            .insert("arrow:Army 4".into(), (0, DAY as u32, 2));
        let rows = arrows_effect(&w, &mut ledger, 2 * DAY);
        assert_eq!(rows[0]["count"], json!({"on_track": 1, "overdue": 1}));
        assert_eq!(rows[0]["as_predicted"], json!(1));
        assert!(
            arrows_effect(&w, &mut ledger, 2 * DAY + 5).is_empty(),
            "once a game day"
        );
        w.states.get_mut(&1).unwrap().controller = Some("GER".into());
        let rows = arrows_effect(&w, &mut ledger, 3 * DAY);
        assert_eq!(rows[0]["count"], json!({"overdue": 1, "taken_in_time": 1}));
        assert!(
            !ledger.gate.contains_key("arrow:Army 2"),
            "a taken arrow leaves the count"
        );
        w.armies.clear();
        w.army_index.clear();
        let rows = arrows_effect(&w, &mut ledger, 4 * DAY);
        assert_eq!(rows[0]["count"], json!({"army_gone": 1}));
        assert!(
            arrows_effect(&w, &mut ledger, 5 * DAY).is_empty(),
            "nothing left to check"
        );
    }
}

#[cfg(test)]
mod cover_split_tests {
    use super::*;
    use crate::exec_units::synth;
    use crate::exec_units::world::{Army, Group, PlanOrder};

    /// A group of two armies: A1 on states 1-2 (the allocation's cover), A2 on states 3-4 (the
    /// target's border); the group's root front stands with every division.
    fn world() -> World {
        let mut w = synth::line(4, 40, 3.0);
        let on = |w: &World, st: &[u32]| -> Vec<usize> {
            (0..w.divs.len())
                .filter(|i| w.divs[*i].state.is_some_and(|s| st.contains(&s)))
                .collect()
        };
        let (a1, a2) = (on(&w, &[1, 2]), on(&w, &[3, 4]));
        assert!(!a1.is_empty() && !a2.is_empty());
        for (n, d) in [("A1", a1), ("A2", a2)] {
            w.army_index.insert(n.into(), w.armies.len());
            let mut states: BTreeMap<StateId, u32> = BTreeMap::new();
            for i in &d {
                *states.entry(w.divs[*i].state.unwrap_or(0)).or_default() += 1;
            }
            w.armies.push(Army {
                name: n.into(),
                group: Some("G".into()),
                divs: d,
                states,
                ..Default::default()
            });
        }
        w.groups.push(Group {
            name: "G".into(),
            armies: vec!["A1".into(), "A2".into()],
            orders: vec![PlanOrder {
                id: 1,
                kind: "front".into(),
                divisions: 40,
                ..Default::default()
            }],
            ..Default::default()
        });
        w
    }

    fn plan() -> GroupPlan {
        GroupPlan {
            op: "computed:E".into(),
            group: "G".into(),
            enemies: vec!["E".into()],
            armies: ["A1".to_string(), "A2".to_string()].into_iter().collect(),
            border: [3, 4].into_iter().collect(),
            objective: Some(1003),
            deadline: None,
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
        }
    }

    /// Four wars of the gate's Poland bed: the operation's offensive went to a group whose
    /// divisions stood mostly on the allocation's cover. The army standing on the cover is named
    /// one of the plan's covers (row with its inputs), an unread allocation keeps every army as
    /// cover, and with a cover the group takes no offensive or execute even with its root front
    /// standing: the attacking army draws its own front and arrow.
    #[test]
    fn the_group_front_holds_the_cover_and_only_the_attacking_army_attacks() {
        let w = world();
        let cover: BTreeSet<StateId> = [1, 2].into_iter().collect();
        let mut ledger = Ledger::default();
        let mut gp = GroupPlans::of(&[plan()]);
        let rows = covers_by_allocation(&mut gp, &w, Some(Some(&cover)), &mut ledger, 0);
        assert_eq!(gp.plans[0].covers, vec!["A1".to_string()], "{rows:?}");
        assert!(
            rows.iter().any(|r| r["kind"] == "group_covers"
                && r["armies"].as_array().is_some_and(|a| a.len() == 2)),
            "{rows:?}"
        );
        // the group as a whole mostly on the cover, no army alone: the most covered army goes first
        let mut mixed = w.clone();
        let (i1, i2) = (mixed.army_index["A1"], mixed.army_index["A2"]);
        let (d1, d2) = (mixed.armies[i1].divs.clone(), mixed.armies[i2].divs.clone());
        let (h1, h2) = (d1.len() / 2, d2.len() / 2);
        mixed.armies[i1].divs = d1[..h1].iter().chain(&d2[..h2]).copied().collect();
        mixed.armies[i2].divs = d1[h1..].iter().chain(&d2[h2..]).copied().collect();
        let wide: BTreeSet<StateId> = [1, 2, 3].into_iter().collect();
        let mut gm = GroupPlans::of(&[plan()]);
        covers_by_allocation(
            &mut gm,
            &mixed,
            Some(Some(&wide)),
            &mut Ledger::default(),
            0,
        );
        let rest: (usize, usize) = mixed
            .armies
            .iter()
            .filter(|a| (a.name == "A1" || a.name == "A2") && !gm.plans[0].covers.contains(&a.name))
            .fold((0, 0), |s, a| {
                (
                    s.0 + a
                        .divs
                        .iter()
                        .filter(|d| mixed.divs[**d].state.is_some_and(|x| wide.contains(&x)))
                        .count(),
                    s.1 + a.divs.len(),
                )
            });
        assert!(
            !gm.plans[0].covers.is_empty() && 2 * rest.0 <= rest.1,
            "{:?} {rest:?}",
            gm.plans[0].covers
        );
        // UNKNOWN allocation: every army is a cover
        let mut gu = GroupPlans::of(&[plan()]);
        let rows = covers_by_allocation(&mut gu, &w, None, &mut Ledger::default(), 0);
        assert_eq!(gu.plans[0].covers.len(), 2);
        assert!(rows
            .iter()
            .any(|r| r["cover_states"] == "UNKNOWN:allocation"));
        // no focus yet: nothing named
        let mut gn = GroupPlans::of(&[plan()]);
        assert!(
            covers_by_allocation(&mut gn, &w, Some(None), &mut Ledger::default(), 0).is_empty()
                && gn.plans[0].covers.is_empty()
        );
        // the orders over two settles: never a group offensive or execute; A2 gets its own front
        let mut sent: Vec<Order> = Vec::new();
        for hour in (0..3 * SETTLE).step_by(2) {
            let (o, _) = simple_war(&gp, &w, &mut ledger, hour);
            for s in ledger
                .sent
                .values_mut()
                .filter(|s| s.state == SentState::Pending)
            {
                s.state = SentState::Applied;
            }
            sent.extend(o);
        }
        assert!(
            !sent
                .iter()
                .any(|o| o.objects.iter().any(|x| x == "army_group:G")
                    && (o.tool == "hoi4_army_offensive" || o.args.get("execute").is_some())),
            "{sent:?}"
        );
        assert!(
            !sent.iter().any(|o| o.args["army"] == "A1"),
            "the cover gets no attack order: {sent:?}"
        );
        assert!(
            sent.iter()
                .any(|o| o.args["army"] == "A2" && o.tool == "hoi4_army_front"),
            "{sent:?}"
        );
    }
}
