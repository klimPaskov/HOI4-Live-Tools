//! PIECE 2: FORCE ALLOCATION over every segment and the reserve, and the command structure.
//!
//! Objective, stated: hold every segment that must be held (at war or hostile) at the least force
//! that reaches the hold confidence ([`super::front::Segment::need`]); spend the rest where the
//! expected gain per day is highest; keep what is left as a reserve behind the weakest valuable
//! segment. Gain per day of n attackers on segment s:
//!     gain_s(n) = value_s × p_s(n) × min(ratio_s(n), 4) / 4
//! (p the attack odds, ratio the force ratio: a bigger ratio advances faster, capped where the
//! game's width and speed stop paying). Attacks come in packages: a segment is opened only with
//! the attackers that reach `attack_confidence` (concentration: no force is spread thin over
//! many weak attacks); packages are taken by gain per division, best first, then single extra
//! divisions by marginal gain. Separable and greedy by ratio, which is optimal for a concave
//! gain per segment and a good bound for the package step (the knapsack's greedy).
//!
//! Hysteresis: the quotas of the previous allocation stand unless the front changed materially
//! or a held segment fell below its need; divisions keep their task when their segment still has
//! room (the first pass), so a re-run moves only what must move. Operation claims are fixed
//! inputs: an operation's divisions are never allocated elsewhere.
//!
//! Command structure ([`structure`]): few armies (no more than the line divisions need at the
//! commanders' limits), every army in an army group under a field marshal, groups made as the
//! armies need them (no cap of two), each step strictly lowering a potential (armies above need,
//! armies over their limit, armies without a group) so nothing is created and dissolved again.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use serde_json::{json, Value};

use super::core_draft::{GameHour, DAY};
use super::front::{FrontModel, FrontParams, Relation};
use super::odds::{self, Fighter, Ground, GroundRules};
use super::world::{StateId, World};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Task {
    Hold(String),
    Attack(String),
    Reserve(String),
    /// claimed by an operation: (operation id, role)
    Op(String, String),
    /// on a group plan's front or offensive: (army group, the order that carries it)
    Front(String, i64),
}

/// A division's front task: (army group, order id).
pub type FrontTask = (String, i64);

/// THE TASK MAP KNOWS THE FRONT (a campaign game: the defence took 39 divisions out of the
/// attacking group in two weeks, its front went from 60 to 21 of 75 divisions and stayed there
/// 170 days, because nothing knew which division was on the group's front): every division a
/// group's front order or one of its offensives carries (the read's `division_ids`) has a front
/// task (the group, the most specific order). `kept` is the previous map: a division that left
/// the order (moved for a defence answer) keeps its front task while its group still has that
/// order and it carries no other, so it rejoins when that answer ends.
pub fn front_tasks(w: &World, kept: &BTreeMap<String, FrontTask>) -> BTreeMap<String, FrontTask> {
    let mut out: BTreeMap<String, FrontTask> = BTreeMap::new();
    let mut orders: BTreeMap<i64, String> = BTreeMap::new();
    for g in &w.groups {
        for root in g.orders.iter().filter(|o| o.kind == "front") {
            orders.insert(root.id, g.name.clone());
            for c in &root.children {
                orders.insert(c.id, g.name.clone());
                for d in &c.division_ids {
                    out.insert(d.clone(), (g.name.clone(), c.id));
                }
            }
            for d in &root.division_ids {
                out.entry(d.clone()).or_insert((g.name.clone(), root.id));
            }
        }
    }
    for (d, (g, o)) in kept {
        let Some(&i) = w.div_index.get(d) else {
            continue;
        };
        let free_of_orders = w.divs[i].plan_order.is_none_or(|x| x == 0 || x == *o);
        if !out.contains_key(d) && orders.get(o) == Some(g) && free_of_orders {
            out.insert(d.clone(), (g.clone(), *o));
        }
    }
    out.retain(|d, _| w.div_index.contains_key(d));
    out
}

/// The own states a group's front covers (its front orders' states).
pub fn front_states(w: &World, group: &str) -> BTreeSet<StateId> {
    w.groups
        .iter()
        .filter(|g| g.name == group)
        .flat_map(|g| g.orders.iter().filter(|o| o.kind == "front"))
        .flat_map(|o| {
            o.states
                .iter()
                .copied()
                .chain(o.children.iter().flat_map(|c| c.states.iter().copied()))
        })
        .collect()
}

impl Task {
    pub fn segment(&self) -> Option<&str> {
        match self {
            Task::Hold(s) | Task::Attack(s) | Task::Reserve(s) => Some(s),
            Task::Op(..) | Task::Front(..) => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Allocation {
    /// division id -> task
    pub task: BTreeMap<String, Task>,
    /// segment key -> (hold quota, attack quota)
    pub quota: BTreeMap<String, (usize, usize)>,
    pub armour_axis: Option<String>,
    /// the segment the reserve stands behind (kept against small changes)
    pub reserve_at: Option<String>,
    /// the place the reserve would move to and the hour it first became the choice: it moves
    /// only once that place stayed the choice for the reserve's march there
    pub reserve_move: Option<(String, GameHour)>,
    pub objective: f64,
    /// divisions still missing on must-hold segments after every free division was used
    pub hold_shortfall: usize,
    pub made_at: GameHour,
    pub front_signature: u64,
    /// divisions whose task changed against the previous allocation
    pub moved: usize,
    /// every division on a group plan's front (claimed by an operation or not): (group, order)
    pub front: BTreeMap<String, FrontTask>,
    /// divisions the allocation spends (no claim, no front task)
    pub free: usize,
    /// per enemy front at war or of the operation: the divisions of the attack pool it was given
    /// by the value they add there
    pub pool_shares: BTreeMap<String, usize>,
    /// per segment key: front-task divisions standing on it, counted toward its hold
    pub covered: BTreeMap<String, usize>,
    /// per segment key the operation attacks: the group front's divisions standing there that
    /// attack with it (the group front's offensive is part of the main effort: bed 253fe3db held
    /// 98 to 111 divisions on a group front and the allocation funded no attack although the bed
    /// attacked from the first day of the war)
    pub front_attack: BTreeMap<String, usize>,
    /// the reserve decision with its inputs: the answer to the enemy's best concentration, what
    /// the attack leaves uncommitted, whether the main effort is superior, what is withheld
    pub reserve: Option<Value>,
    /// with an operation: own divisions on its borders (hold + attack quotas) over the enemy's
    pub attack_ratio: Option<f64>,
    /// with an operation: what each other border keeps and why ({key, tag, keeps, enemy, why})
    pub screens: Vec<Value>,
    /// screens whose quota rose against the previous allocation (a growing threat pulls back)
    pub raised: Vec<Value>,
    /// the operation's enemies it was made for
    pub focus: BTreeSet<String>,
    /// with an operation: each stretch of its border, own (hold, attack) against the enemy seen
    pub stretches: Vec<Value>,
    /// fault rows of the run (`no_attack_funded`)
    pub faults: Vec<Value>,
    /// decision rows of the run (`operation_shape`: per front the shape funded, its value, the
    /// runner-up and why)
    pub decisions: Vec<Value>,
    /// divisions standing on a border of a war due released from a group claim or a group
    /// front to that border's hold
    pub war_due_kept: BTreeSet<String>,
    /// claimed divisions (a group claim or an operation's) released to a border's hold: the
    /// claims the allocation saw are its `Task::Op` plus these (a re-run compares them)
    pub claims_released: usize,
    /// per border of a war due: its hold need, what stands, what the allocation holds there
    pub war_due: Vec<Value>,
    /// the countries of the war due this allocation was made for (a change re-runs it)
    pub war_due_tags: BTreeSet<String>,
    /// the front task map the run was given (`AllocParams::front`): the re-run test compares the
    /// next read with this, not with `front`, which the run trims (war due, cut off, cover cap)
    pub front_in: BTreeMap<String, FrontTask>,
    /// per cover group: (its front divisions, the hold need of the borders it covers, the
    /// divisions it keeps, the divisions given to the free force); need None = UNKNOWN
    pub cover_claim: BTreeMap<String, (usize, Option<usize>, usize, usize)>,
    /// the cover groups the run was given (a change re-runs it)
    pub cover_groups: BTreeSet<String>,
    /// the divisions the cover cap took off cover fronts for the free force
    pub cover_freed: BTreeSet<String>,
}

impl Allocation {
    /// What the attack was funded with, for a recovery that closes by effect: attack-task
    /// divisions and the group fronts' attackers, the cover divisions freed and how many of them
    /// attack, the cover groups whose need is UNKNOWN (their claim is not verified as no more than
    /// their need). `funded` holds only with an operation, attackers above zero and no UNKNOWN.
    pub fn attack_funding(&self) -> Value {
        let attack = self
            .task
            .values()
            .filter(|t| matches!(t, Task::Attack(_)))
            .count();
        let front_attack: usize = self.front_attack.values().sum();
        let freed: Vec<&String> = self.cover_freed.iter().collect();
        let freed_attacking = freed
            .iter()
            .filter(|d| matches!(self.task.get(**d), Some(Task::Attack(_))))
            .count();
        let unknown: Vec<&String> = self
            .cover_claim
            .iter()
            .filter(|(_, c)| c.1.is_none())
            .map(|(g, _)| g)
            .collect();
        json!({"operation": !self.focus.is_empty(), "attackers": attack + front_attack, "attack_tasks": attack, "front_attack": front_attack,
            "cover_freed": freed.len(), "cover_freed_attacking": freed_attacking, "cover_need_unknown": unknown,
            "funded": !self.focus.is_empty() && attack + front_attack > 0 && unknown.is_empty()})
    }

    pub fn json(&self) -> Value {
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for t in self.task.values() {
            let k = match t {
                Task::Hold(_) => "hold",
                Task::Attack(_) => "attack",
                Task::Reserve(_) => "reserve",
                Task::Op(..) => "operation",
                Task::Front(..) => "front",
            };
            *by.entry(k.into()).or_default() += 1;
        }
        json!({"tasks": by, "free": self.free, "pool_shares": self.pool_shares, "front": self.front.len(), "covered": self.covered, "front_attack": self.front_attack, "reserve": self.reserve, "armour_axis": self.armour_axis, "objective": (self.objective * 100.0).round() / 100.0,
               "hold_shortfall": self.hold_shortfall, "moved": self.moved, "attack_ratio": self.attack_ratio,
               "screens": self.screens, "raised": self.raised, "stretches": self.stretches, "shapes": self.decisions,
               "quota": self.quota.iter().filter(|(_, q)| q.0 + q.1 > 0).map(|(k, q)| json!([k, q.0, q.1])).collect::<Vec<_>>()})
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AllocParams {
    /// a re-run's quota on a segment stands when the new one differs by no more than this share
    pub quota_hysteresis: f64,
    /// share of the free force kept back as reserve before attacks are packaged (a strong
    /// player keeps a counter-attack force; 0 when the plan wants everything in)
    pub reserve_share: f64,
    pub attack_cap: usize,
    /// the enemies of the running (or preparing) land operation: their borders get what the
    /// objective needs, every other border what its enemy actually threatens
    pub focus: BTreeSet<String>,
    /// how the operation shapes are scored (plan `units.shapes`)
    pub shapes: ShapeParams,
    /// countries never screened at peace: faction members, subjects, our overlord, countries we
    /// guarantee or that guarantee us (the diplomacy read)
    pub friendly: BTreeSet<String>,
    /// neutrals a war with is planned (a war goal, a plan declaration): screened in full
    pub planned_war: BTreeSet<String>,
    /// neighbours at peace whose dated declaration is within its preparation and march lead:
    /// screened at the war need (`need_if_war`), with the borders at war, before any other screen
    pub war_due: BTreeSet<String>,
    /// a neutral with no planned war keeps this share of the defenders its seen divisions need
    /// (0: no screen)
    pub neutral_share: f64,
    /// the front task map ([`front_tasks`]): those divisions are the group plans', never the
    /// allocation's to hold, attack or keep in reserve, and they count toward the hold of the
    /// segment they stand on (they hold the line they attack from)
    pub front: BTreeMap<String, FrontTask>,
    /// the cover groups of the command structure (`lane::Cover::groups`): their group front
    /// claims only the hold need of the borders it covers; the rest is the free force's
    pub cover_groups: BTreeSet<String>,
    /// the full supply read of the hour ([`super::theatre::SUPPLY_READ`]): what each attacking
    /// stretch carries; None = unread, named in the stretch's `supply_bound` row
    pub supply: Option<super::theatre::SupplyPicture>,
    /// `hoi4_resources` of the hour (the fuel the attack weighs); None = unread, named
    pub resources: Option<Value>,
    /// the divisions a cut-off stretch keeps, each with its stretch's states (the lane's stretch
    /// map, the one the defence reads): such a division is never handed a hold outside them
    pub stretch: BTreeMap<String, BTreeSet<StateId>>,
}

impl Default for AllocParams {
    fn default() -> Self {
        AllocParams {
            quota_hysteresis: 0.15,
            reserve_share: 0.1,
            attack_cap: 64,
            focus: BTreeSet::new(),
            shapes: ShapeParams::default(),
            friendly: BTreeSet::new(),
            planned_war: BTreeSet::new(),
            war_due: BTreeSet::new(),
            neutral_share: 0.25,
            front: BTreeMap::new(),
            cover_groups: BTreeSet::new(),
            supply: None,
            resources: None,
            stretch: BTreeMap::new(),
        }
    }
}

impl AllocParams {
    pub fn from_plan(plan: &Value) -> AllocParams {
        let d = AllocParams::default();
        let a = &plan["units"]["allocation"];
        AllocParams {
            quota_hysteresis: a["quota_hysteresis"].as_f64().unwrap_or(d.quota_hysteresis),
            reserve_share: a["reserve_share"].as_f64().unwrap_or(d.reserve_share),
            attack_cap: a["attack_cap"]
                .as_u64()
                .map(|x| x as usize)
                .unwrap_or(d.attack_cap),
            shapes: ShapeParams::from_plan(plan),
            neutral_share: a["neutral_screen_share"]
                .as_f64()
                .map(|x| x.clamp(0.0, 1.0))
                .unwrap_or(d.neutral_share),
            ..d
        }
    }
}

/// From a `hoi4_diplomacy_state` read: (the countries never screened at peace: faction
/// members, subjects, overlord, guarantees either way; the targets of our war goals).
pub fn diplomacy_sides(d: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let tag = |v: &Value| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v["tag"].as_str().map(str::to_string))
            .filter(|t| !t.is_empty())
    };
    let me = tag(&d["player"]);
    let mut friendly = BTreeSet::new();
    for m in d["faction"]["faction"]["members"]
        .as_array()
        .into_iter()
        .flatten()
    {
        friendly.extend(tag(m));
    }
    for k in [
        "subjects",
        "overlord",
        "guarantees_given",
        "guarantees_received",
    ] {
        for r in d[k].as_array().into_iter().flatten() {
            friendly.extend(
                tag(&r["with"])
                    .or_else(|| tag(&r["subject"]))
                    .or_else(|| tag(&r["from"]))
                    .or_else(|| tag(&r["to"])),
            );
        }
    }
    let goals = d["own_war_goals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| tag(&g["target"]))
        .collect();
    if let Some(me) = me {
        friendly.remove(&me);
    }
    (friendly, goals)
}

/// Hops between states over the map's province graph and the reads' adjacency (BFS once per
/// source state, cached for the allocation call).
pub struct Hops {
    graph: HashMap<StateId, BTreeSet<StateId>>,
    cache: HashMap<StateId, HashMap<StateId, u32>>,
    /// states another country controls (a division of ours does not march through them)
    foreign: HashSet<StateId>,
    land: HashMap<StateId, HashSet<StateId>>,
    /// own states the province graph has not been read for: while any is missing the links
    /// between our states are not known, and no border reads as cut off
    unmapped: BTreeSet<StateId>,
    /// land body of each state not another country controls (states joined over such land) and
    /// each body's own-state count; the main body is the largest
    body: HashMap<StateId, usize>,
    body_size: Vec<usize>,
}

impl Hops {
    pub fn new(w: &World) -> Hops {
        let mut graph: HashMap<StateId, BTreeSet<StateId>> = w.adj.clone();
        for p in w.provs.values() {
            for (n, _) in &p.neighbours {
                if let Some(q) = w.provs.get(n) {
                    if q.state != p.state {
                        graph.entry(p.state).or_default().insert(q.state);
                        graph.entry(q.state).or_default().insert(p.state);
                    }
                }
            }
        }
        let foreign = w
            .states
            .iter()
            .filter(|(s, x)| {
                x.controller.as_deref().is_some_and(|c| !c.is_empty()) && !w.is_own(**s)
            })
            .map(|(s, _)| *s)
            .collect();
        let mapped: HashSet<StateId> = w.provs.values().map(|p| p.state).collect();
        let unmapped = w
            .states
            .keys()
            .filter(|s| w.is_own(**s) && !mapped.contains(s))
            .copied()
            .collect();
        let mut h = Hops {
            graph,
            cache: HashMap::new(),
            foreign,
            land: HashMap::new(),
            unmapped,
            body: HashMap::new(),
            body_size: Vec::new(),
        };
        let mut own: Vec<StateId> = w.states.keys().filter(|s| w.is_own(**s)).copied().collect();
        own.sort_unstable();
        for o in own {
            if h.body.contains_key(&o) {
                continue;
            }
            let id = h.body_size.len();
            let land: Vec<StateId> = h.by_land(o).iter().copied().collect();
            let n = land.iter().filter(|x| w.is_own(**x)).count();
            for x in land {
                h.body.insert(x, id);
            }
            h.body_size.push(n);
        }
        h
    }

    /// Own states without a province graph read (empty: our land's links are known).
    pub fn unmapped(&self) -> &BTreeSet<StateId> {
        &self.unmapped
    }

    /// The states reachable from `s` over land no other country controls (`s` itself always).
    pub fn by_land(&mut self, s: StateId) -> &HashSet<StateId> {
        if !self.land.contains_key(&s) {
            let mut seen = HashSet::from([s]);
            let mut q = VecDeque::from([s]);
            while let Some(x) = q.pop_front() {
                for n in self.graph.get(&x).into_iter().flatten() {
                    if !self.foreign.contains(n) && seen.insert(*n) {
                        q.push_back(*n);
                    }
                }
            }
            self.land.insert(s, seen);
        }
        &self.land[&s]
    }

    /// A division standing at `a` is cut off from `b`: the reads give a path, but every one
    /// crosses a state another country controls (an exclave, or a border behind an enemy's
    /// land). No known path at all is not cut off (the reads are short, not the march), and
    /// nothing is while an own state's provinces are unread (the own-to-own links come only from
    /// the province graph: without it every border reads as reachable only across its enemy).
    pub fn cut_off(&mut self, a: Option<StateId>, b: StateId) -> bool {
        let Some(a) = a else { return false };
        if !self.unmapped.is_empty() || !self.from(b).contains_key(&a) {
            return false;
        }
        let Some(&bb) = self.body.get(&b) else {
            return false;
        };
        // a division on another country's state is where its own-land neighbours are
        let at: BTreeSet<usize> = if self.foreign.contains(&a) {
            self.graph
                .get(&a)
                .into_iter()
                .flatten()
                .filter_map(|n| self.body.get(n).copied())
                .collect()
        } else {
            self.body.get(&a).copied().into_iter().collect()
        };
        if at.is_empty() || at.contains(&bb) {
            return false;
        }
        // apart only from or to an outlying piece of our land: a read whose own states fall into
        // pieces none larger than the rest (links between our states not in it) cuts nothing
        let main = self.body_size.iter().copied().max().unwrap_or(0);
        self.body_size[bb] < main || at.iter().all(|x| self.body_size[*x] < main)
    }

    pub fn from(&mut self, s: StateId) -> &HashMap<StateId, u32> {
        if !self.cache.contains_key(&s) {
            let mut d = HashMap::new();
            let mut q = VecDeque::new();
            d.insert(s, 0);
            q.push_back(s);
            while let Some(x) = q.pop_front() {
                let k = d[&x];
                for n in self.graph.get(&x).into_iter().flatten() {
                    if !d.contains_key(n) {
                        d.insert(*n, k + 1);
                        q.push_back(*n);
                    }
                }
            }
            self.cache.insert(s, d);
        }
        &self.cache[&s]
    }

    /// Hops from a to b; unknown (no path in the reads) counts as far.
    pub fn between(&mut self, a: Option<StateId>, b: StateId) -> u32 {
        match a {
            Some(a) => self.from(b).get(&a).copied().unwrap_or(64),
            None => 64,
        }
    }
}

/// The hold a border needs from the shared assessment (the allocation's holds use it, and the cover
/// cap): with no operation, or on the operation's own enemy, the frontage need (at peace the need
/// if war came); elsewhere the defenders the odds need against the enemy seen there, on our ground,
/// forts and rivers at the hold confidence, capped by the full hold; a border of a war due keeps
/// its war need; a neutral with no planned war its threat share. Returns the need and why.
fn border_hold_need(
    w: &World,
    s: &super::front::Segment,
    fp: &FrontParams,
    gr: &GroundRules,
    ap: &AllocParams,
    focused: bool,
) -> (usize, &'static str) {
    let focus = ap.focus.contains(&s.tag);
    if !focused || focus {
        return (
            if s.relation == Relation::Peace {
                s.need_if_war
            } else {
                s.need
            },
            if focus { "operation" } else { "hold" },
        );
    }
    if s.battles.iter().any(|(we_attack, _)| !we_attack) {
        return (s.need, "its enemy attacks here: held in full");
    }
    // what is seen there, not the enemy reader's worst case (a live bed: hold needs of 337
    // divisions against expectations on every hostile border left nothing to attack with)
    let foe = Fighter {
        class: fp.enemy_class,
        ..Fighter::infantry()
    };
    let foes = vec![foe; s.enemy_seen.or(s.enemy).unwrap_or(0.0).round().max(0.0) as usize];
    let g_def = Ground {
        terrain: s.terrain,
        river: s.river,
        forts: s.own_forts,
        planning: 0.0,
        air_share: s.air_share.map(|x| 1.0 - x),
        weather: s.weather,
        frontage: s.frontage,
        entrenched: true,
    };
    // capped by the full hold (at peace: the hold if war came); never zero while the
    // neighbour has divisions there
    let floor = usize::from(s.enemy_seen.or(s.enemy).unwrap_or(0.0) > 0.0);
    let full = odds::defenders_needed(
        &foes,
        Fighter::infantry(),
        &g_def,
        &gr.for_foe(&w.side, &s.tag),
        fp.hold_confidence,
        96,
    )
    .min(s.need.max(s.need_if_war))
    .max(floor);
    // A NEUTRAL IS SCREENED BY ITS THREAT (a live bed: 32 divisions asked against a neutral
    // that never moved while the operation ran short): no war planned with it, its share of
    // the full screen, zero when the plan says so
    if s.relation == Relation::Peace && ap.war_due.contains(&s.tag) {
        return (
            full.max(s.need_if_war),
            "a border of a war due: its war need stands before the declaration",
        );
    }
    if s.relation == Relation::Peace && !ap.planned_war.contains(&s.tag) {
        let q = (full as f64 * ap.neutral_share).ceil() as usize;
        return (if ap.neutral_share > 0.0 { q.max(floor) } else { 0 }, "a neutral's screen: no war is planned with it, its threat share of the defenders the odds need against what is seen");
    }
    // THE COVER STANDING AT THE DECLARATION STAYS (a war bed: the guarantor's border was kept at
    // its war need, 10, before the declaration; at war the keep fell to 3 against the 7 seen, the
    // cover left for the attack, and three days later the 28 the guarantor brought raised it to 9
    // with 4 standing): at war a border keeps what stands on it up to its war need (the defenders
    // against the enemy it can bring), never pulling more in than the odds on what is seen ask
    if s.relation == Relation::War {
        let stay = s.own.len().min(s.need_if_war);
        if stay > full {
            return (stay, "a border at war keeps the cover standing on it up to its war need (the enemy it can bring), above the odds on what is seen");
        }
    }
    (full, "a screen: the defenders the odds need against the enemy seen, on our forts and rivers; it has not attacked here")
}

/// One attacked stretch's supply bound ([`super::theatre::axis_bound`] over the stretch's own
/// provinces): returns the shape's extra attackers `n` cut to what the supply carries (the total
/// attacking there, holders and front included, never above `carries.max(standing)`) and, when
/// the carry is read, the most the stretch's attack quota may stand at. One `supply_bound` row per
/// stretch with the bound and its inputs; an unread carry, fuel or fill is named in `unknown` and
/// cuts nothing (the war readiness counts the unread supply as missing).
fn supply_bound_step(
    s: &super::front::Segment,
    ap: &AllocParams,
    held: usize,
    front: usize,
    n: usize,
    rows: &mut Vec<Value>,
) -> (usize, Option<usize>) {
    let provs: BTreeSet<u32> = s.own_provinces.iter().copied().collect();
    let b = super::theatre::axis_bound(ap.supply.as_ref(), &provs, ap.resources.as_ref());
    let standing = s.own.len();
    let (kept, cap_q1) = match b.carry.carries {
        Some(c) => {
            let total = c.max(standing);
            (
                n.min(total.saturating_sub(held + front)),
                Some(total.saturating_sub(front).max(held)),
            )
        }
        None => (n, None),
    };
    rows.push(json!({"kind": "supply_bound", "stretch": s.key, "tag": s.tag, "attackers_shape": n, "attackers": kept, "cut": n - kept,
        "held": held, "front": front, "standing": standing, "bound": b.carry.carries.map(|c| c.max(standing)), "inputs": b.row(),
        "reason": match b.carry.carries {
            Some(_) if kept < n => "the stretch's supply carries fewer attackers than the shape gave: the rest go to the next front or stay the reserve",
            Some(_) => "the stretch's supply carries the shape's attackers",
            None => "the stretch's supply carry is UNKNOWN (named): the shape's attackers stand, the war readiness counts the supply as missing",
        }}));
    (kept, cap_q1)
}

/// A COVER FRONT CLAIMS ONLY ITS BORDERS' HOLD NEED (a war bed: one cover group's front held 76 of
/// 98 divisions against a war-due border whose hold need was 13, and the operation was funded with
/// 12-13 attackers, no_attack_funded every hour the front stood): per cover group, the need is the
/// sum of the assessment's hold need ([`border_hold_need`]) over the borders its front's states
/// face, less what the war-due and cut-off steps already kept there. Its front keeps that many,
/// those standing on each border first, then by id; the rest leaves the front for the free
/// force. A border whose enemy is unread, or a front whose states face no read border, makes the
/// need UNKNOWN: nothing is freed and the row says so. One `cover_claim` row per group.
fn cap_cover_claims(
    w: &World,
    m: &FrontModel,
    ap: &AllocParams,
    claims: &BTreeMap<String, (String, String)>,
    need_of: &dyn Fn(&super::front::Segment) -> (usize, &'static str),
    kept_for: &BTreeMap<String, usize>,
    out: &mut Allocation,
) {
    // THE CAP NEVER SWITCHES OFF WITH THE GROUP OBJECT (a lost war's replay: in 33 of 366 runs
    // before the declaration the cover group was not one by the command structure's sides for that
    // hour, its front kept all 84 divisions, 14 were free and the target's border stood 14-16
    // short): a group's front is a cover by what it holds, every group whose front states face no
    // border of the operation's target, as well as the structure's cover groups. With no target
    // (no operation preparing or running) nothing is a cover by its front: the free force would
    // have nowhere to go, and a front is not reorganised for nothing
    let mut groups: BTreeSet<String> = ap.cover_groups.clone();
    if !ap.focus.is_empty() {
        let fronts: BTreeSet<&String> = out.front.values().map(|(g, _)| g).collect();
        for g in fronts {
            let states = front_states(w, g);
            let faces: Vec<&str> = m
                .segments
                .iter()
                .filter(|s| states.contains(&s.own_state))
                .map(|s| s.tag.as_str())
                .collect();
            if !faces.is_empty() && !faces.iter().any(|t| ap.focus.contains(*t)) {
                groups.insert(g.clone());
            }
        }
    }
    for g in &groups {
        let mut mine: Vec<String> = out
            .front
            .iter()
            .filter(|(d, (gg, _))| gg == g && !claims.contains_key(*d))
            .map(|(d, _)| d.clone())
            .collect();
        if mine.is_empty() {
            continue;
        }
        mine.sort();
        let cover_by = if ap.cover_groups.contains(g) {
            "cover group of the command structure"
        } else {
            "group front facing no target border"
        };
        let states = front_states(w, g);
        let segs: Vec<&super::front::Segment> = m
            .segments
            .iter()
            .filter(|s| states.contains(&s.own_state))
            .collect();
        let unread: Vec<&str> = segs
            .iter()
            .filter(|s| s.enemy_seen.or(s.enemy).is_none())
            .map(|s| s.key.as_str())
            .collect();
        let by_seg: Vec<(&super::front::Segment, usize, &'static str)> = segs
            .iter()
            .map(|s| {
                let (n, why) = need_of(s);
                (
                    *s,
                    n.saturating_sub(kept_for.get(&s.key).copied().unwrap_or(0)),
                    why,
                )
            })
            .collect();
        let inputs: Vec<Value> = by_seg
            .iter()
            .map(|(s, n, why)| json!({"key": s.key, "tag": s.tag, "relation": format!("{:?}", s.relation), "war_due": ap.war_due.contains(&s.tag),
                "need": n, "why": why, "kept_by_war_due_or_cut": kept_for.get(&s.key).copied().unwrap_or(0), "standing": s.own.len(),
                "enemy_seen": s.enemy_seen, "enemy": s.enemy, "terrain": format!("{:?}", s.terrain), "river": s.river, "forts": s.own_forts}))
            .collect();
        let tags: BTreeSet<&str> = segs.iter().map(|s| s.tag.as_str()).collect();
        let claimed = mine.len();
        if segs.is_empty() || !unread.is_empty() {
            out.cover_claim
                .insert(g.clone(), (claimed, None, claimed, 0));
            out.decisions.push(json!({"kind": "cover_claim", "group": g, "cover_by": cover_by, "tags": tags, "states": states, "claimed": claimed, "need": "UNKNOWN", "kept": claimed, "freed": 0,
                "unknown": if segs.is_empty() { json!("no read border faces the front's states") } else { json!({"enemy_unread": unread}) }, "inputs": inputs,
                "reason": "the hold need of the borders this cover front holds is not known: it keeps every division it has (nothing freed on an unread need)"}));
            continue;
        }
        let need: usize = by_seg.iter().map(|x| x.1).sum();
        let mut kept: BTreeSet<String> = BTreeSet::new();
        // those standing on each border first, up to its need
        for (s, n, _) in &by_seg {
            let mut here = 0;
            for &i in &s.own {
                if here >= *n {
                    break;
                }
                let id = &w.divs[i].id;
                if mine.binary_search(id).is_ok() && kept.insert(id.clone()) {
                    here += 1;
                }
            }
        }
        // then the rest of the need: on the front's states first, then by id
        let on_front = |id: &String| {
            w.div_index
                .get(id)
                .and_then(|i| w.divs[*i].state)
                .is_some_and(|st| states.contains(&st))
        };
        let rest: Vec<&String> = mine
            .iter()
            .filter(|d| on_front(d))
            .chain(mine.iter().filter(|d| !on_front(d)))
            .collect();
        for d in rest {
            if kept.len() >= need {
                break;
            }
            kept.insert(d.clone());
        }
        let freed: Vec<&String> = mine.iter().filter(|d| !kept.contains(*d)).collect();
        for d in &freed {
            out.task.remove(*d);
            out.front.remove(*d);
            out.cover_freed.insert((*d).clone());
        }
        out.cover_claim
            .insert(g.clone(), (claimed, Some(need), kept.len(), freed.len()));
        out.decisions.push(json!({"kind": "cover_claim", "group": g, "cover_by": cover_by, "tags": tags, "states": states, "claimed": claimed, "need": need, "kept": kept.len(), "freed": freed.len(),
            "inputs": inputs,
            "reason": if freed.is_empty() { "the cover front holds no more than its borders' hold need: it keeps them all" }
                else { "the cover front keeps its borders' hold need (threat seen, ground, forts, rivers); every division above it is the free force's for the attack" }}));
    }
}

/// Whether a division may hold at `state`: not one a cut-off stretch keeps, or the state is in
/// its stretch (the lane's stretch map, [`AllocParams::stretch`]).
fn stretch_allows(ap: &AllocParams, id: &str, state: StateId) -> bool {
    ap.stretch.get(id).is_none_or(|st| st.contains(&state))
}

/// COVER FUNDED BEFORE THE OPERATION CLAIMS (a war bed: the operation claimed 171 of 172 divisions
/// and on the declaration day the joiner's border stood at 0 of its war need of 10; the allocation
/// screened it with what was left): the borders of a war due that no operation attacks (the
/// target's without an operation, the joiners') short of their war need are filled from the
/// operation's claims by exactly the shortfall the free force cannot reach, nearest first, never a
/// division that cannot march there or that a cut-off stretch keeps elsewhere. Needs are never
/// lowered; the released divisions join the free force the holds take first. One row names what
/// the operation gave up and the inputs (need, standing, free that reach, shortfall).
#[allow(clippy::too_many_arguments)]
fn fund_cover_from_claims(
    w: &World,
    m: &FrontModel,
    ap: &AllocParams,
    claims: &BTreeMap<String, (String, String)>,
    hold_need: &dyn Fn(&super::front::Segment) -> (usize, &'static str),
    hops: &mut Hops,
    prev: Option<&Allocation>,
    out: &mut Allocation,
) {
    // A BORDER AT WAR IS COVER TOO, NOT ONLY A WAR DUE (war beds: on the declaration day the
    // guarantor joined, its border left the war-due set, the operation's claim grew from 88 to 152
    // divisions and the guarantor's border stood at 1 of the 5-6 its allocation kept for weeks):
    // with the operation's enemies known (`focus`), every border at war or hostile that it does
    // not attack is funded from the claims at the hold need its quota asks (the same
    // assessment), a war due's at its war need; with none known no war border is a cover
    let segs: Vec<&super::front::Segment> = m
        .segments
        .iter()
        .filter(|s| {
            (ap.war_due.contains(&s.tag) || (!ap.focus.is_empty() && s.relation != Relation::Peace))
                && !ap.focus.contains(&s.tag)
                && !ap.friendly.contains(&s.tag)
        })
        .collect();
    if segs.is_empty() || claims.is_empty() {
        return;
    }
    let unbound = |id: &str, out: &Allocation| {
        out.war_due_kept.contains(id) || (!claims.contains_key(id) && !out.front.contains_key(id))
    };
    let on_due: BTreeSet<usize> = segs.iter().flat_map(|s| s.own.iter().copied()).collect();
    // what each border lacks with the unbound divisions standing on it
    let mut short: Vec<(&super::front::Segment, usize, usize, usize)> = Vec::new();
    for s in &segs {
        let need = if s.relation == Relation::Peace {
            s.need_if_war.max(s.need)
        } else {
            hold_need(s).0
        };
        let standing = s
            .own
            .iter()
            .filter(|i| unbound(&w.divs[**i].id, out))
            .count();
        if standing < need {
            short.push((s, need, standing, need - standing));
        }
    }
    if short.is_empty() {
        return;
    }
    let lacking: usize = short.iter().map(|x| x.3).sum();
    // the free divisions standing elsewhere that can march to a short border
    let free_reach = (0..w.divs.len())
        .filter(|i| !on_due.contains(i) && unbound(&w.divs[*i].id, out))
        .filter(|i| {
            short.iter().any(|(s, ..)| {
                !hops.cut_off(w.divs[*i].state, s.own_state)
                    && stretch_allows(ap, &w.divs[*i].id, s.own_state)
            })
        })
        .count();
    let shortfall = lacking.saturating_sub(free_reach);
    if shortfall == 0 {
        return;
    }
    // the operation's claimed divisions by their nearest short border they can reach. THE COVER
    // ONCE CHOSEN STAYS CHOSEN (a war bed: of the 8 released each hour from three weeks before the
    // war, a different 8 every few hours among divisions at the same distance, 30 divisions in
    // all; none marched long enough to arrive and 1 of 10 stood on the declaration day): a
    // division the previous allocation held on one of these borders goes first
    let short_keys: BTreeSet<&str> = short.iter().map(|x| x.0.key.as_str()).collect();
    // (then one it kept for a war due border at all)
    let was_cover = |id: &str| match prev {
        Some(p) if matches!(p.task.get(id), Some(Task::Hold(k)) if short_keys.contains(k.as_str())) => {
            0u8
        }
        Some(p) if p.war_due_kept.contains(id) => 1,
        _ => 2,
    };
    let mut cand: Vec<(u8, u32, &str, usize, &str)> = Vec::new();
    for (i, d) in w.divs.iter().enumerate() {
        if !matches!(out.task.get(&d.id), Some(Task::Op(..))) {
            continue;
        }
        let mut best: Option<(u32, &str)> = None;
        for (s, ..) in &short {
            if !hops.cut_off(d.state, s.own_state) && stretch_allows(ap, &d.id, s.own_state) {
                let here = (hops.between(d.state, s.own_state), s.key.as_str());
                if best.is_none_or(|b| here < b) {
                    best = Some(here);
                }
            }
        }
        if let Some((h, k)) = best {
            cand.push((was_cover(&d.id), h, d.id.as_str(), i, k));
        }
    }
    cand.sort();
    let mut taken: Vec<Value> = Vec::new();
    for (_, h, _, i, k) in cand.into_iter().take(shortfall) {
        let id = w.divs[i].id.clone();
        let (op, role) = claims.get(&id).cloned().unwrap_or_default();
        out.task.remove(&id);
        out.claims_released += 1;
        out.war_due_kept.insert(id.clone());
        taken.push(json!({"division": id, "operation": op, "role": role, "nearest": k, "hops": h}));
    }
    out.decisions.push(json!({"kind": "cover_from_operation", "tags": short.iter().map(|x| x.0.tag.clone()).collect::<BTreeSet<_>>(),
        "borders": short.iter().map(|(s, need, standing, lack)| json!({"stretch": s.key, "tag": s.tag, "need": need, "standing": standing, "lacking": lack})).collect::<Vec<_>>(),
        "lacking": lacking, "free_that_reach": free_reach, "shortfall": shortfall, "taken": taken.len(), "unmet": shortfall - taken.len(), "from": taken,
        "reason": "the borders of a war due stand at their war need before the operation claims: the operation gives up the shortfall the free force cannot reach, nearest first"}));
}

/// Allocate. `claims`: division id -> (operation, role) fixed by the operation layer.
/// `prev`: the previous allocation for hysteresis.
#[allow(clippy::too_many_arguments)]
pub fn allocate(
    w: &World,
    m: &FrontModel,
    fp: &FrontParams,
    gr: &GroundRules,
    ap: &AllocParams,
    claims: &BTreeMap<String, (String, String)>,
    prev: Option<&Allocation>,
    hour: GameHour,
) -> Allocation {
    let mut out = Allocation {
        made_at: hour,
        front_signature: m.signature,
        war_due_tags: ap.war_due.clone(),
        front_in: ap.front.clone(),
        cover_groups: ap.cover_groups.clone(),
        ..Default::default()
    };
    for (d, (op, role)) in claims {
        if w.div_index.contains_key(d) {
            out.task
                .insert(d.clone(), Task::Op(op.clone(), role.clone()));
        }
    }
    // the group plans' divisions keep their front task (an operation's claim stands over it)
    out.front = ap
        .front
        .iter()
        .filter(|(d, _)| w.div_index.contains_key(*d))
        .map(|(d, t)| (d.clone(), t.clone()))
        .collect();
    for (d, (g, o)) in &out.front {
        if !claims.contains_key(d) {
            out.task.insert(d.clone(), Task::Front(g.clone(), *o));
        }
    }
    // A BORDER THE DUE WAR OPENS KEEPS WHAT STANDS ON IT (a war bed: the Polish preparation's
    // group took the divisions standing on France's border, a joiner's, and 1-2 of its 9 stood
    // there on the declaration day): on each border of a war due that no operation attacks, the
    // divisions standing there that only a group claim or a group front holds are released to
    // its hold, up to its war need, before the operation's claims are counted
    let focus_set = &ap.focus;
    let mut kept_for: BTreeMap<String, usize> = BTreeMap::new();
    for s in m
        .segments
        .iter()
        .filter(|s| ap.war_due.contains(&s.tag) && !focus_set.contains(&s.tag))
    {
        let need = s.need_if_war.max(s.need);
        let mut have = s
            .own
            .iter()
            .filter(|i| {
                let id = &w.divs[**i].id;
                !claims.contains_key(id) && !out.front.contains_key(id)
            })
            .count();
        for &i in &s.own {
            if have >= need {
                break;
            }
            let id = w.divs[i].id.clone();
            // a division of a state facing two borders is kept for one of them, never counted twice
            if out.war_due_kept.contains(&id) {
                continue;
            }
            let group_claim = claims.get(&id).is_some_and(|(_, role)| role == "group");
            let front_only = !claims.contains_key(&id) && out.front.contains_key(&id);
            if group_claim || front_only {
                out.claims_released += usize::from(group_claim);
                out.task.remove(&id);
                out.front.remove(&id);
                out.war_due_kept.insert(id);
                *kept_for.entry(s.key.clone()).or_default() += 1;
                have += 1;
            }
        }
    }
    // A BORDER THE FREE FORCE CANNOT REACH KEEPS WHAT STANDS ON IT (a war bed: the exclave's
    // divisions went with their group front to the main border in peace; the allocation then held
    // the exclave with 26 divisions of the western cover that could never cross the enemy's land
    // to it, and the enemy took 14 of its provinces): on each border of an enemy at war or due,
    // the operation's own included, cut off from most of our divisions (fewer of them reach it
    // over land no other country controls than not), the divisions standing there that only a
    // group claim or a group front holds are released to its hold, up to its need less the free
    // divisions that can reach it. AN OPERATION'S CLAIM DOES NOT EMPTY IT (the war record of the
    // gate's Poland war: the exclave's hold stood at 0 of 11 for the whole war, its standing
    // divisions were the operation's and no free division could reach it): a division the
    // operation claims, whatever its role, is kept there too up to that need; the operation keeps
    // the rest, and the row names how many came from it
    let mut hops = Hops::new(w);
    let in_stretch = |id: &str, state: StateId| stretch_allows(ap, id, state);
    let mut cut_states: BTreeSet<StateId> = BTreeSet::new();
    let at_stake = m
        .segments
        .iter()
        .any(|s| s.relation == Relation::War || ap.war_due.contains(&s.tag));
    if at_stake && !hops.unmapped().is_empty() {
        let u = hops.unmapped();
        out.decisions.push(json!({"kind": "reach_unread", "own_states_unmapped": u.len(), "states": u.iter().take(12).collect::<Vec<_>>(),
            "reason": "an own state's province graph is not read: our land's links are unknown, so every border counts as reachable (no exclave kept)"}));
    }
    for s in m
        .segments
        .iter()
        .filter(|s| s.relation == Relation::War || ap.war_due.contains(&s.tag))
    {
        if kept_for.contains_key(&s.key) {
            continue;
        }
        let need = s.need_if_war.max(s.need);
        let unbound = |id: &str| {
            !claims.contains_key(id) && !out.front.contains_key(id) || out.war_due_kept.contains(id)
        };
        let (mut have, mut reach, mut cut) = (0, 0, 0);
        for d in &w.divs {
            if hops.cut_off(d.state, s.own_state) {
                cut += 1;
            } else {
                reach += 1;
                have += usize::from(unbound(&d.id));
            }
        }
        if cut <= reach {
            continue;
        }
        cut_states.insert(s.own_state);
        let mut from_operation = 0usize;
        for &i in &s.own {
            if have >= need {
                break;
            }
            let id = w.divs[i].id.clone();
            // a division of a state facing two borders is kept for one of them, never counted twice
            if out.war_due_kept.contains(&id) {
                continue;
            }
            let claimed = claims.get(&id);
            // the stretch's holder (an army every division of which stands on this border's side
            // of the cut) already holds it: counted, never re-tasked
            let holder = w.divs[i]
                .army
                .as_ref()
                .and_then(|a| w.army_index.get(a))
                .map(|ai| &w.armies[*ai])
                .is_some_and(|a| {
                    a.divs
                        .iter()
                        .all(|d| !hops.cut_off(w.divs[*d].state, s.own_state))
                });
            if holder && claimed.is_some_and(|(_, role)| role != "group") {
                have += 1;
                continue;
            }
            let front_only = claimed.is_none() && out.front.contains_key(&id);
            if claimed.is_some() || front_only {
                if claimed.is_some() {
                    out.claims_released += 1;
                    from_operation += usize::from(claimed.is_some_and(|(_, role)| role != "group"));
                }
                out.task.remove(&id);
                out.front.remove(&id);
                out.war_due_kept.insert(id);
                *kept_for.entry(s.key.clone()).or_default() += 1;
                have += 1;
            }
        }
        out.decisions.push(json!({"kind": "cut_off_border", "stretch": s.key, "tag": s.tag, "state": s.own_state, "reach": reach, "cut": cut,
            "need": need, "kept": kept_for.get(&s.key).copied().unwrap_or(0), "from_operation": from_operation,
            "reason": "most of our divisions reach this border only across land another country controls: it keeps what stands on it"}));
    }
    let focus = |s: &super::front::Segment| ap.focus.contains(&s.tag);
    let focused = !ap.focus.is_empty() && m.segments.iter().any(focus);
    fund_cover_from_claims(
        w,
        m,
        ap,
        claims,
        &|s| border_hold_need(w, s, fp, gr, ap, focused),
        &mut hops,
        prev,
        &mut out,
    );
    cap_cover_claims(
        w,
        m,
        ap,
        claims,
        &|s| border_hold_need(w, s, fp, gr, ap, focused),
        &kept_for,
        &mut out,
    );
    let free: Vec<usize> = (0..w.divs.len())
        .filter(|i| {
            let id = &w.divs[*i].id;
            out.war_due_kept.contains(id)
                || (!claims.contains_key(id) && !out.front.contains_key(id))
        })
        .collect();
    out.free = free.len();
    // ---- quotas
    let material = prev.is_none_or(|p| p.front_signature != m.signature);
    let mut quota: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    // THE OPERATION GETS WHAT ITS OBJECTIVE NEEDS (a live bed: 53 of 122 divisions on the Polish
    // border against 48, about 1.1 to 1, the rest held against a France that never attacked):
    // with an operation, its enemy's borders are worked from its preparation on (peace segments
    // too: divisions need days to arrive); every other border keeps what its enemy actually
    // threatens: the defenders the odds need against the divisions seen next to it, on our
    // forts and rivers, with no per-province line while that enemy has not attacked there (a
    // screen); an enemy that attacks there is held in full. No reserve is kept back: the rest
    // goes to the operation
    out.focus = ap.focus.clone();
    // (with an operation, every other neighbour with divisions across keeps a screen, at peace
    // too: an operation never uncovers another border; a live bed's group front marched the
    // whole western cover east and a border toward an armed neighbour stood empty)
    let armed = |s: &super::front::Segment| s.enemy_seen.or(s.enemy).unwrap_or(0.0) > 0.0;
    let must: Vec<usize> = (0..m.segments.len())
        .filter(|i| {
            m.segments[*i].relation != Relation::Peace
                || ap.war_due.contains(&m.segments[*i].tag)
                || (focused
                    && (focus(&m.segments[*i])
                        || (armed(&m.segments[*i]) && !ap.friendly.contains(&m.segments[*i].tag))))
        })
        .collect();
    // THE FRONT HOLDS THE LINE IT ATTACKS FROM (every operation_shape row of a campaign game had
    // `free 0` and attack 0: the operation's own border was held at its full need from the free
    // force, 58 divisions on one Polish stretch, while the group front's divisions standing there
    // were not counted, so nothing was left to attack with): a front-task division counts toward
    // the hold of the segment it stands on, each once
    let mut covered: BTreeMap<usize, usize> = BTreeMap::new();
    // where a front division counts among the stretches it could count on: the one its hold misses
    // most, then the one with more enemy seen; never the first by name (a renamed country moved a
    // division of a state facing two countries from one count to the other)
    let pick = |c: &BTreeMap<usize, usize>, js: &mut dyn Iterator<Item = usize>| -> Option<usize> {
        js.max_by(|a, b| {
            let gap =
                |j: &usize| m.segments[*j].need as i64 - c.get(j).copied().unwrap_or(0) as i64;
            let seen = |j: &usize| m.segments[*j].enemy_seen.unwrap_or(0.0);
            gap(a)
                .cmp(&gap(b))
                .then(seen(a).total_cmp(&seen(b)))
                .then(b.cmp(a))
        })
    };
    let mut group_front: BTreeMap<String, BTreeSet<StateId>> = BTreeMap::new();
    for d in out.front.keys() {
        let st = w.div_index.get(d).and_then(|i| w.divs[*i].state);
        // on a border cut off from the main force its holds come from what was kept above, never
        // from front divisions counted where they stand today
        if st.is_some_and(|st| cut_states.contains(&st)) {
            continue;
        }
        if let Some(si) = pick(
            &covered,
            &mut must
                .iter()
                .copied()
                .filter(|&j| Some(m.segments[j].own_state) == st),
        ) {
            *covered.entry(si).or_default() += 1;
            continue;
        }
        // ONE POOL (bed 253fe3db-1912: 106 of 122 divisions were a group front's, standing behind
        // the border, counted nowhere, and the allocation funded nothing): a front division not yet
        // on a border counts on its group front's border, the least covered stretch first, so the
        // balance sees the force the group brings
        let (g, _) = &out.front[d];
        let fs = group_front
            .entry(g.clone())
            .or_insert_with(|| front_states(w, g));
        let at = must
            .iter()
            .copied()
            .filter(|&j| {
                fs.contains(&m.segments[j].own_state)
                    || m.segments[j].enemy_states.iter().any(|t| fs.contains(t))
            })
            .filter(|j| !cut_states.contains(&m.segments[*j].own_state));
        if let Some(si) = pick(&covered, &mut at.collect::<Vec<_>>().into_iter()) {
            *covered.entry(si).or_default() += 1;
        }
    }
    let cov = |i: usize| covered.get(&i).copied().unwrap_or(0);
    out.covered = covered
        .iter()
        .map(|(i, n)| (m.segments[*i].key.clone(), *n))
        .collect();
    let foe = Fighter {
        class: fp.enemy_class,
        ..Fighter::infantry()
    };
    let hold_need = |s: &super::front::Segment| border_hold_need(w, s, fp, gr, ap, focused);
    let mut left = free.len();
    // holds first, the most threatened (largest gap) first. With an operation, in three passes
    // so that it never uncovers another border and is never starved by screens at peace: (1)
    // every other border at war or hostile its screen in full, every other border at peace its
    // floor (a division while the neighbour has divisions there); (2) the operation's own
    // holds; (3) the peace screens up to what the odds need. (A replayed bed: with the
    // operation's holds first every screen kept 0 against 5 to 7 divisions seen across; with all
    // screens first the operation's border kept 0.)
    let mut order = must.clone();
    // ties by the enemy seen there, never by name
    order.sort_by(|a, b| {
        let gap = |i: &usize| {
            hold_need(&m.segments[*i])
                .0
                .saturating_sub(m.segments[*i].own.len())
        };
        let seen = |i: &usize| m.segments[*i].enemy_seen.unwrap_or(0.0);
        gap(b).cmp(&gap(a)).then(seen(b).total_cmp(&seen(a)))
    });
    let screen_at_peace = |s: &super::front::Segment| {
        focused && !focus(s) && s.relation == Relation::Peace && !ap.war_due.contains(&s.tag)
    };
    let mut need_of: BTreeMap<usize, (usize, &'static str)> = BTreeMap::new();
    // A HOLD IS FUNDED FROM WHAT CAN REACH IT (the exclave above: its 26-division quota was spent on
    // divisions that never arrived while the operation went short): a border some free divisions
    // are cut off from gets at most the free divisions that reach it, less what the borders on the
    // same land already took
    let mut reach_cap: BTreeMap<usize, usize> = BTreeMap::new();
    for &i in &must {
        let st = m.segments[i].own_state;
        let n = free
            .iter()
            .filter(|j| !hops.cut_off(w.divs[**j].state, st))
            .count();
        if n < free.len() {
            reach_cap.insert(i, n);
        }
    }
    // A CUT-OFF BORDER IS FUNDED FIRST FROM WHAT REACHES IT (war beds: the exclave's border 5:POL
    // stood 6 of its need 11 and 763:POL 3 of 5 with 17-29 divisions able to reach them; the cut-off
    // step counted those free divisions as its cover, then the other borders' holds spent the
    // free count first and the exclave's hold quota was 0): the divisions that reach a border cut
    // off from the main force can serve nowhere else, so its hold takes them before any other
    // border's (pass 0), up to its need and what reaches it
    for pass in 0..4 {
        for &i in &order {
            let s = &m.segments[i];
            let (need, _) = *need_of.entry(i).or_insert_with(|| hold_need(s));
            let want = match pass {
                0 if cut_states.contains(&s.own_state) => need,
                1 if !focused || !focus(s) => {
                    if screen_at_peace(s) {
                        need.min(usize::from(armed(s)))
                    } else {
                        need
                    }
                }
                2 if focused && focus(s) => need,
                3 if screen_at_peace(s) => need,
                _ => continue,
            };
            let want = want.saturating_sub(cov(i));
            let had = quota.get(&s.key).map_or(0, |q| q.0);
            let mut q = want.saturating_sub(had).min(left);
            if let Some(&cap) = reach_cap.get(&i) {
                let land = hops.by_land(s.own_state).clone();
                let taken_here: usize = must
                    .iter()
                    .filter(|j| land.contains(&m.segments[**j].own_state))
                    .filter_map(|j| quota.get(&m.segments[*j].key))
                    .map(|q| q.0)
                    .sum();
                q = q.min(cap.saturating_sub(taken_here));
            }
            left -= q;
            quota.insert(s.key.clone(), (had + q, 0));
        }
    }
    for &i in &order {
        let s = &m.segments[i];
        let (need, why) = need_of[&i];
        let q = quota.get(&s.key).map_or(0, |q| q.0);
        out.hold_shortfall += need.saturating_sub(q + cov(i));
        if focused && !focus(s) {
            let side = if s.relation != Relation::Peace {
                "hostile"
            } else if ap.friendly.contains(&s.tag) {
                "friendly"
            } else {
                "neutral"
            };
            // the border's daily cover line: what its allocation keeps there (quota and front
            // divisions counted on it), what stands there now and the shortfall
            let alloc = q + cov(i);
            out.screens.push(json!({"key": s.key, "tag": s.tag, "side": side, "keeps": q, "allocation": alloc, "standing": s.own.len(), "short": alloc.saturating_sub(s.own.len()),
                "enemy_seen": s.enemy_seen, "enemy_expected": s.enemy, "full_need": s.need, "why": why}));
        }
    }
    // attack: on each enemy front the operation shapes (broad offensive, concentrated
    // spearheads, encirclement, hold) are scored with the same odds as expected progress toward
    // the enemy's surrender minus expected losses over the horizon; the best allowed one is
    // funded and a decision row names it, its value, the runner-up and why (November's live
    // Poland was won with every line division attacking on one front: against a weak enemy the
    // broad shape wins on these numbers, against a strong one the concentrated ones)
    // the reserve answers the enemy's best single concentration on a border it can reach
    // (FrontModel::reserve_answer: the holds are sized against the conserved enemy); without an
    // operation the plan's reserve share stands when larger
    let share_keep = if focused {
        0
    } else {
        ((left as f64) * ap.reserve_share).floor() as usize
    };
    let mut attackable = left;
    let ground = |s: &super::front::Segment| Ground {
        terrain: s.terrain,
        river: s.river,
        forts: s.enemy_forts,
        planning: s.planning,
        air_share: s.air_share,
        weather: s.weather,
        frontage: s.frontage,
        entrenched: fp.entrenched,
    };
    let sp = &ap.shapes;
    // with an operation only its enemy's borders attack (one offensive war at a time), its peace
    // borders too while it prepares; otherwise every border at war
    let mut by_tag: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for &i in &must {
        let s = &m.segments[i];
        // EVERY ENEMY AT WAR IS IN THE ONE VALUATION (a campaign record: the operation's focus
        // listed five countries while a sixth was at war with us; its border was only screened and
        // its front never valued): the operation's borders and every border at war share the pool
        if s.relation == Relation::War || (focused && focus(s)) {
            by_tag.entry(s.tag.clone()).or_default().push(i);
        }
    }
    // the attack pool as fighters, best first: the free divisions the holds leave (the holds take
    // the weakest), so the shapes value armour as armour
    let mut pool_f: Vec<Fighter> = free
        .iter()
        .filter(|i| w.role(**i).attacks())
        .filter_map(|i| m.fighters.get(*i).copied())
        .collect();
    pool_f.sort_by(|a, b| b.value().total_cmp(&a.value()));
    let width = if pool_f.is_empty() {
        Fighter::infantry().width
    } else {
        pool_f.iter().map(|f| f.width.max(1.0)).sum::<f64>() / pool_f.len() as f64
    };
    let fits = |s: &super::front::Segment| {
        (s.frontage.max(1.0) * (gr.width_per_province + gr.width_extra_direction) / width).floor()
            as usize
    };
    let at_war = |segs: &[usize]| {
        segs.iter()
            .any(|i| m.segments[*i].relation == Relation::War)
    };
    // what each enemy at war adds a day with its faction (the enemy reader's memory), shared over
    // its stretches by their charge: a coalition's growth comes to its fronts as its force stands
    // there; None (UNKNOWN) when any member's growth is unread
    let charge = |s: &super::front::Segment| {
        s.enemy
            .unwrap_or(0.0)
            .max(s.enemy_attack.unwrap_or(0.0))
            .max(0.0)
    };
    let grow_of = |s: &super::front::Segment| -> Option<f64> {
        let faction = w.enemy_growth.get(&s.tag).and_then(|g| g.1.clone());
        let mut members: Vec<&str> = w
            .enemy_growth
            .iter()
            .filter(|(_, g)| faction.is_some() && g.1 == faction)
            .map(|(k, _)| k.as_str())
            .collect();
        if !members.contains(&s.tag.as_str()) {
            members.push(s.tag.as_str());
        }
        let per_day: f64 = members
            .iter()
            .map(|t| w.enemy_growth.get(*t).and_then(|g| g.0))
            .sum::<Option<f64>>()?;
        let total: f64 = m
            .segments
            .iter()
            .filter(|x| x.relation == Relation::War && members.contains(&x.tag.as_str()))
            .map(charge)
            .sum();
        Some(if total > 0.0 {
            per_day * charge(s) / total
        } else {
            0.0
        })
    };
    let worst_extra = |s: &super::front::Segment| -> Option<usize> {
        let of_tag = || m.segments.iter().filter(|x| x.tag == s.tag);
        // the reader's worst case is read only where its estimate reached a segment of the enemy
        of_tag().find(|x| x.enemy_expected.is_some())?;
        let free = of_tag()
            .map(|x| (x.enemy_worst.unwrap_or(0.0) - x.enemy_seen.unwrap_or(0.0)).max(0.0))
            .fold(0.0, f64::max);
        let total: f64 = of_tag().map(charge).sum();
        let mine = (free
            - of_tag()
                .map(|x| (charge(x) - x.enemy_seen.unwrap_or(0.0)).max(0.0))
                .sum::<f64>())
        .max(0.0);
        Some(if total > 0.0 {
            (mine * charge(s) / total).round() as usize
        } else {
            0
        })
    };
    let stretches_of = |segs: &[usize], quota: &BTreeMap<String, (usize, usize)>| -> Vec<Stretch> {
        segs.iter()
            .map(|&i| {
                let s = &m.segments[i];
                let n = quota.get(&s.key).map_or(0, |q| q.0) + cov(i);
                let mut holders: Vec<Fighter> = s
                    .own
                    .iter()
                    .take(n)
                    .filter_map(|d| m.fighters.get(*d).copied())
                    .collect();
                holders.resize(n, Fighter::infantry());
                Stretch {
                    seg: i,
                    holders,
                    foes: vec![
                        foe;
                        s.enemy_attack.or(s.enemy).unwrap_or(0.0).round().max(0.0) as usize
                    ],
                    foes_later: vec![foe; charge(s).round() as usize],
                    foe,
                    grow: grow_of(s),
                    plan_stands: s.plan_stands,
                    moving: s.offensive_moving,
                    worst_extra: worst_extra(s),
                    side: gr.for_foe(&w.side, &s.tag).foe_value,
                    ground: ground(s),
                    value: s.value,
                    fits: fits(s),
                }
            })
            .collect()
    };
    // the fronts in the order of what their best shape makes of the whole free force
    let mut fronts: Vec<(f64, String)> = by_tag
        .iter()
        .map(|(t, segs)| {
            let sts = stretches_of(segs, &quota);
            let own: Vec<StateId> = segs.iter().map(|i| m.segments[*i].own_state).collect();
            let v = choose_shape(
                &sts,
                &own,
                &pool_f[..attackable.min(pool_f.len())],
                ap.attack_cap,
                &mut hops,
                gr,
                sp,
                at_war(segs),
            )
            .0
            .value;
            (v, t.clone())
        })
        .collect();
    fronts.sort_by(|a, b| b.0.total_cmp(&a.0));
    // THE RESERVE IS NOT A SECOND FULL HOLD (the recorded Polish hours: a reserve answer of 58 to 66
    // divisions taken from the pool on top of holds already sized against the same enemy, so the
    // enemy was answered twice and no attack was funded). The reserve answers the enemy's best
    // single concentration beyond its conserved charge (FrontModel::reserve_answer); what the
    // best attack leaves uncommitted counts toward it, and an attack whose every attacked stretch
    // reaches the attack confidence pins the enemy that must answer it: an enemy that masses
    // elsewhere uncovers its own line, and our attackers and their second line are the answer.
    // Only the part neither covers is withheld from the attack.
    let (reserve_keep, reserve_row) = {
        let main = fronts.first().map(|(_, t)| t.clone());
        let (used, superior, p_min) = match &main {
            Some(t) => {
                let segs = &by_tag[t];
                let sts = stretches_of(segs, &quota);
                let own: Vec<StateId> = segs.iter().map(|i| m.segments[*i].own_state).collect();
                let best = choose_shape(
                    &sts,
                    &own,
                    &pool_f[..left.min(pool_f.len())],
                    ap.attack_cap,
                    &mut hops,
                    gr,
                    sp,
                    at_war(segs),
                )
                .0;
                let planning = (!at_war(segs)).then_some(sp.planning_ready);
                let ps: Vec<f64> = best
                    .attack
                    .iter()
                    .zip(&best.att)
                    .filter(|((i, n), _)| *n > 0 || !sts[*i].holders.is_empty())
                    .map(|((i, _), f)| stretch_rate(&sts[*i], f, planning, gr, sp).2)
                    .collect();
                let used: usize = best.attack.iter().map(|(_, n)| n).sum();
                let p_min = ps.iter().copied().fold(f64::INFINITY, f64::min);
                (
                    used,
                    !ps.is_empty() && p_min >= fp.attack_confidence,
                    if ps.is_empty() { 0.0 } else { p_min },
                )
            }
            None => (0, false, 0.0),
        };
        let uncommitted = left.saturating_sub(used);
        let answer_left = if superior {
            0
        } else {
            m.reserve_line.saturating_sub(uncommitted)
        };
        let keep = share_keep.max(answer_left).min(left);
        let row = json!({"kind": "reserve", "answer": m.reserve_line, "demand_in_depth": m.reserve_answer, "share_keep": share_keep, "free": left,
            "attack_uses": used, "uncommitted": uncommitted, "main_front": main, "attack_p_min": (p_min * 1000.0).round() / 1000.0,
            "confidence": fp.attack_confidence, "superior": superior, "withheld": keep,
            "why": if superior { "every attacked stretch of the main effort reaches the attack confidence: the attack pins the enemy's free mass, its attackers answer a concentration" }
                   else if answer_left == 0 { "what the attack leaves uncommitted covers the reserve's answer" }
                   else { "the attack is not superior and leaves less uncommitted than the answer: the rest is withheld" }});
        (keep, row)
    };
    out.reserve = Some(reserve_row);
    attackable = left.saturating_sub(reserve_keep);
    for f in fronts.iter_mut().filter(|_| reserve_keep > 0) {
        let segs = &by_tag[&f.1];
        let sts = stretches_of(segs, &quota);
        let own: Vec<StateId> = segs.iter().map(|i| m.segments[*i].own_state).collect();
        f.0 = choose_shape(
            &sts,
            &own,
            &pool_f[..attackable.min(pool_f.len())],
            ap.attack_cap,
            &mut hops,
            gr,
            sp,
            at_war(segs),
        )
        .0
        .value;
    }
    fronts.sort_by(|a, b| b.0.total_cmp(&a.0));
    // ONE POOL BY THE VALUE OF BEATING EACH ENEMY (the recorded western hours: the first front in
    // the order took what its shape could use and the next took the rest, first come first
    // served; a greedy split by value per division then fed fronts already winning, as a frontal
    // attack on the main enemy pays only past the depth it needs): each front's best shape is
    // valued at every share of the pool on a grid of 32 steps, and the shares that give the
    // largest total value are taken (ties to fewer divisions: what adds nothing stays uncommitted)
    let (budget, whole): (Vec<usize>, Vec<f64>) = {
        let unit = attackable.div_ceil(32).max(1);
        let steps = attackable.div_ceil(unit);
        let size = |j: usize| (j * unit).min(attackable);
        let curve: Vec<Vec<f64>> = (0..fronts.len())
            .map(|k| {
                let segs = &by_tag[&fronts[k].1];
                let sts = stretches_of(segs, &quota);
                let own: Vec<StateId> = segs.iter().map(|i| m.segments[*i].own_state).collect();
                (0..=steps)
                    .map(|j| {
                        choose_shape(
                            &sts,
                            &own,
                            &pool_f[..size(j).min(pool_f.len())],
                            ap.attack_cap,
                            &mut hops,
                            gr,
                            sp,
                            at_war(segs),
                        )
                        .0
                        .value
                        .max(0.0)
                    })
                    .collect()
            })
            .collect();
        // best[j]: the largest total of the fronts so far with j steps; pick[k][j] the steps front k takes
        let mut best = vec![0.0f64; steps + 1];
        let mut pick: Vec<Vec<usize>> = Vec::new();
        for c in &curve {
            let mut nb = vec![f64::NEG_INFINITY; steps + 1];
            let mut np = vec![0usize; steps + 1];
            for j in 0..=steps {
                for i in 0..=j {
                    let v = best[j - i] + c[i];
                    if v > nb[j] + 1e-9 {
                        nb[j] = v;
                        np[j] = i;
                    }
                }
            }
            best = nb;
            pick.push(np);
        }
        let top = best.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mut j = (0..=steps).find(|j| best[*j] >= top - 1e-9).unwrap_or(0);
        let mut b = vec![0usize; fronts.len()];
        for k in (0..fronts.len()).rev() {
            let i = pick[k][j];
            b[k] = i;
            j -= i;
        }
        let mut left = attackable;
        (
            b.iter()
                .map(|i| {
                    let n = size(*i).min(left);
                    left -= n;
                    n
                })
                .collect(),
            curve.iter().map(|c| c[steps]).collect(),
        )
    };
    out.pool_shares = fronts
        .iter()
        .zip(&budget)
        .map(|((_, t), n)| (t.clone(), *n))
        .collect();
    let mut opened: Vec<usize> = Vec::new();
    let mut pool_off = 0;
    // stretch -> the most its attack quota may stand at by its supply; divisions the bound cut
    let mut supply_caps: BTreeMap<String, usize> = BTreeMap::new();
    let mut supply_cut = 0usize;
    // the stretch the strongest attackers went to (the armour axis), by their mean figure
    let mut strongest: Option<(f64, usize)> = None;
    for (((_, tag), share), with_all) in fronts.iter().zip(&budget).zip(&whole) {
        let segs = &by_tag[tag];
        let sts = stretches_of(segs, &quota);
        let own: Vec<StateId> = segs.iter().map(|i| m.segments[*i].own_state).collect();
        let hi = (pool_off + share).min(pool_f.len());
        let (best, runner, cands, wait_row) = choose_shape(
            &sts,
            &own,
            &pool_f[pool_off.min(hi)..hi],
            ap.attack_cap,
            &mut hops,
            gr,
            sp,
            at_war(segs),
        );
        let key = |i: usize| m.segments[sts[i].seg].key.clone();
        let mut best_p: Option<(usize, usize, f64)> = None;
        // each attacked stretch's supply bound, carried in the front's operation_shape row
        let mut sb_rows: Vec<Value> = Vec::new();
        for (&(i, n), f) in best.attack.iter().zip(&best.att) {
            let s = &m.segments[sts[i].seg];
            // A STRETCH THAT ATTACKS IS HELD BY ITS ATTACKERS (bed 253fe3db-1912: the whole army stood
            // on the Polish border as holders and no attack quota was ever funded, so no army was
            // given an axis): its holders join the attack quota, the line they attack from is theirs,
            // where extra attackers are funded or the holders' own odds (at the planning the shape
            // was scored at) reach the attack confidence; a superior enemy leaves them holding
            let p_scored = stretch_rate(
                &sts[i],
                f,
                (!at_war(segs)).then_some(sp.planning_ready),
                gr,
                sp,
            )
            .2;
            let front_here = cov(sts[i].seg);
            let n_shape = n;
            // THE SUPPLY BOUND (a war bed: a stretch was given 19 attackers at supply 0.087 and
            // supply was not in its missing list): the divisions attacking a stretch never exceed
            // what its own provinces' supply keeps at the game's low-supply line (never below those
            // standing there); the shape's divisions above it go on to the next front's share or
            // stay the named reserve; an unread supply is named in the row, never a cut
            let held_before = quota.get(&s.key).map_or(0, |q| q.0);
            let (n, cap_q1) = supply_bound_step(s, ap, held_before, front_here, n, &mut sb_rows);
            if let Some(c) = cap_q1 {
                supply_caps.insert(s.key.clone(), c);
            }
            supply_cut += n_shape - n;
            let q = quota.get_mut(&s.key).unwrap();
            // a cut-off stretch's holders are its only cover (nothing else can reach it): they keep
            // holding, whatever the odds of an attack from it
            let attacks = !cut_states.contains(&s.own_state)
                && (n > 0 || (q.0 + front_here > 0 && p_scored >= fp.attack_confidence));
            if attacks {
                *q = (0, q.0 + n);
                if front_here > 0 {
                    out.front_attack.insert(s.key.clone(), front_here);
                }
                opened.push(sts[i].seg);
            }
            attackable -= n;
            pool_off += n;
            if n > 0 {
                let v = f.iter().map(Fighter::value).sum::<f64>() / n_shape as f64;
                if strongest.is_none_or(|b| v > b.0 + 1e-9) {
                    strongest = Some((v, sts[i].seg));
                }
            }
            let p = stretch_rate(&sts[i], f, None, gr, sp).2;
            if best_p.is_none_or(|b| p > b.2) {
                best_p = Some((i, n, p));
            }
        }
        out.objective += best.value.max(0.0);
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        let why = match &runner {
            Some(r) => format!(
                "{} {:.2} over {} {:.2}: progress {:.2}, losses {:.2}, pocket {:.2} over {} days (runner-up: progress {:.2}, losses {:.2}, pocket {:.2})",
                best.shape.name(), best.value, r.shape.name(), r.value, best.progress, best.losses, best.pocket, sp.horizon_days, r.progress, r.losses, r.pocket
            ),
            None => format!("{} {:.2}: the only allowed shape", best.shape.name(), best.value),
        };
        out.decisions.push(json!({"kind": "operation_shape", "tag": tag, "shape": best.shape.name(), "value": r2(best.value),
            "progress": r2(best.progress), "losses": r2(best.losses), "pocket": r2(best.pocket),
            "attack": best.attack.iter().map(|(i, n)| json!([key(*i), sts[*i].holders.len(), n])).collect::<Vec<_>>(),
            "pocketed": best.pocketed.iter().map(|i| key(*i)).collect::<Vec<_>>(),
            "runner_up": runner.as_ref().map(|r| r.shape.name()), "runner_up_value": runner.as_ref().map(|r| r2(r.value)),
            "candidates": cands.iter().map(|c| json!({"shape": c.shape.name(), "value": r2(c.value), "progress": r2(c.progress), "losses": r2(c.losses),
                "stretches": c.attack.iter().zip(&c.att).map(|((i, n), f)| json!([key(*i), sts[*i].holders.len(), n, sts[*i].fits, sts[*i].foes.len(),
                    r2(stretch_rate(&sts[*i], f, (!at_war(segs)).then_some(sp.planning_ready), gr, sp).2)])).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "allowed": sp.allowed.iter().map(|s| s.name()).collect::<Vec<_>>(), "free": attackable, "wait": wait_row, "why": why,
            "pool_share": share, "value_with_whole_pool": r2(*with_all), "supply_bound": sb_rows,
            "go_hour": (best.shape == Shape::Prepare).then(|| wait_row.as_ref().and_then(|r| r["wait_days"].as_f64()).map(|d| hour + (d * DAY as f64).ceil() as GameHour)).flatten()}));
        // an attack no stretch of which reaches the confidence is a fault row (the threshold or
        // the odds need a look); the shape still attacks, the numbers chose it
        if let Some((i, n, p)) =
            best_p.filter(|b| b.2 < fp.attack_confidence && best.shape != Shape::Prepare)
        {
            let s = &m.segments[sts[i].seg];
            out.faults.push(json!({"kind": "fault", "fault": "no_attack_funded", "code": "no_attack_funded", "stretch": s.key, "tag": s.tag,
                "best_p": p, "attackers": n, "confidence": fp.attack_confidence, "shape": best.shape.name(),
                "why": "no attacked stretch reaches the attack confidence: the best-valued shape attacks anyway"}));
        }
    }
    // what no front's attack adds value with stays uncommitted (the reserve), stated in its row
    if let Some(r) = out.reserve.as_mut() {
        r["unused"] = json!(attackable);
        r["unused_why"] = json!("the pool shares that give the largest total value leave these: no front's best shape gains by them");
        r["supply_bound_cut"] = json!(supply_cut);
        r["supply_bound_stretches"] = json!(supply_caps);
    }
    // hysteresis on quotas: holds keep the previous quota only when the front did not change
    // materially (a hold must answer a new threat); attack quotas keep theirs within the band
    // either way (a re-ranked package elsewhere is not a reason to move divisions)
    if let Some(p) = prev {
        for (k, q) in quota.iter_mut() {
            if let Some(pq) = p.quota.get(k) {
                let close = |a: usize, b: usize| {
                    (a as f64 - b as f64).abs() <= (ap.quota_hysteresis * b.max(1) as f64).max(1.0)
                };
                // a hold below its need is never kept
                if !material && close(q.0, pq.0) && pq.0 >= q.0 {
                    q.0 = pq.0;
                }
                if close(q.1, pq.1) {
                    q.1 = pq.1;
                }
                // the band never lifts an attack above what its stretch's supply carries
                if let Some(c) = supply_caps.get(k) {
                    q.1 = q.1.min(*c);
                }
            }
        }
    }
    if focused {
        let (own, enemy) =
            m.segments
                .iter()
                .filter(|s| focus(s))
                .fold((0usize, 0.0f64), |(o, e), s| {
                    let q = quota.get(&s.key).copied().unwrap_or((0, 0));
                    (
                        o + q.0 + q.1 + out.covered.get(&s.key).copied().unwrap_or(0),
                        e + s.enemy.unwrap_or(0.0),
                    )
                });
        out.attack_ratio = (enemy > 0.0).then(|| (own as f64 / enemy * 100.0).round() / 100.0);
        // every stretch that touches the enemy holds first (its hold need against what is next
        // to it), so concentration never uncovers one (a live bed lost the exclave's southern
        // state on the operation's own border)
        out.stretches = m.segments.iter().filter(|s| focus(s)).map(|s| {
            let q = quota.get(&s.key).copied().unwrap_or((0, 0));
            // attackers: the attack quota plus the front divisions standing there above its hold
            // (they attack from the line they hold); enemy_worst: its best single concentration
            let need = hold_need(s).0;
            let front = out.covered.get(&s.key).copied().unwrap_or(0);
            let attackers = if q.1 > 0 || out.front_attack.contains_key(&s.key) { q.1 + front } else { (q.0 + front).saturating_sub(need) };
            json!({"key": s.key, "hold": q.0, "attack": q.1, "attackers": attackers, "can_fight": fits(s), "front": out.covered.get(&s.key), "need": need,
                   "enemy_seen": s.enemy_seen, "enemy": s.enemy, "enemy_worst": s.enemy_worst, "enemy_expected": s.enemy_expected, "enemy_attack": s.enemy_attack})
        }).collect();
        // WAR READINESS, read from where the divisions stand, not from what a plan claims (once a
        // game day): per axis (a stretch the operation attacks) the divisions wanted, in place,
        // able to fight at once (width) and engaged, their strength, supply, planning and air;
        // each missing item names the producer that owes it; an unread input is UNKNOWN and
        // counts as missing
        if prev.is_none_or(|p| p.made_at / DAY != hour / DAY) {
            let mut axes: Vec<Value> = Vec::new();
            let mut missing_all: BTreeSet<String> = BTreeSet::new();
            for s in m.segments.iter().filter(|s| focus(s)) {
                let q = quota.get(&s.key).copied().unwrap_or((0, 0));
                let front = out.covered.get(&s.key).copied().unwrap_or(0);
                let attackers = if q.1 > 0 || out.front_attack.contains_key(&s.key) {
                    q.1 + front
                } else {
                    (q.0 + front).saturating_sub(hold_need(s).0)
                };
                if attackers == 0 {
                    continue;
                }
                let wanted = q.0 + q.1 + front;
                let read: Vec<&super::world::Div> = s
                    .own
                    .iter()
                    .map(|i| &w.divs[*i])
                    .filter(|d| d.read)
                    .collect();
                let strength = (!read.is_empty())
                    .then(|| read.iter().map(|d| d.strength).sum::<f64>() / read.len() as f64);
                let engaged = s.battles.iter().filter(|(we, _)| *we).count();
                let mut missing: Vec<Value> = Vec::new();
                if s.own.len() < wanted {
                    missing.push(json!({"item": "divisions_in_place", "short": wanted - s.own.len(), "owed_by": "lane:units allocation and march"}));
                }
                if s.planning < sp.planning_ready {
                    missing.push(json!({"item": "planning", "have": s.planning, "want": sp.planning_ready, "owed_by": "lane:units group plan drawn on the axis"}));
                }
                if strength.is_none() {
                    missing.push(json!({"item": "strength", "have": "UNKNOWN:strength", "owed_by": "hoi4_armies read"}));
                }
                if s.own_supply.is_none() {
                    missing.push(json!({"item": "supply", "have": "UNKNOWN:supply", "owed_by": "hoi4_supply read"}));
                }
                if s.air_share.is_none() {
                    missing.push(json!({"item": "air", "have": "UNKNOWN:air_share", "owed_by": "exec_air expected air share"}));
                }
                // what the axis's supply carries (the same bound the attack quota was cut to)
                let sb = super::theatre::axis_bound(
                    ap.supply.as_ref(),
                    &s.own_provinces.iter().copied().collect(),
                    ap.resources.as_ref(),
                );
                match sb.carry.carries {
                    Some(c) if attackers > c.max(s.own.len()) => {
                        missing.push(json!({"item": "supply_carry", "attackers": attackers, "carries": c, "owed_by": "theatre: hubs, railway and trucks of the axis"}));
                    }
                    Some(_) => {}
                    None => missing.push(json!({"item": "supply_carry", "have": "UNKNOWN:supply_carry", "unknown": sb.unknown, "owed_by": "hoi4_supply full read"})),
                }
                if s.relation == Relation::War && q.1 > 0 && engaged == 0 {
                    missing.push(json!({"item": "engaged", "have": 0, "owed_by": "lane:units lines and offensive orders (a funded attack not fighting)"}));
                }
                for x in &missing {
                    missing_all.insert(x["item"].as_str().unwrap_or("").to_string());
                }
                axes.push(json!({"stretch": s.key, "at_war": s.relation == Relation::War, "wanted": wanted, "in_place": s.own.len(), "can_fight": fits(s),
                    "attackers": attackers, "engaged_battles": engaged, "strength": strength, "supply": s.own_supply, "planning": s.planning,
                    "air_share": s.air_share.map_or(json!("UNKNOWN:air_share"), |x| json!(x)), "supply_bound": sb.row(), "missing": missing}));
            }
            out.decisions.push(json!({"kind": "war_readiness", "focus": ap.focus, "ready": !axes.is_empty() && missing_all.is_empty(),
                "axes": axes, "missing": missing_all, "reserve_answer": m.reserve_answer,
                "reason": if axes.is_empty() { "no stretch of the operation is given attackers: nothing to be ready" } else { "per axis from the divisions standing there" }}));
        }
        for sc in &out.screens {
            let k = sc["key"].as_str().unwrap_or("");
            let now = quota.get(k).map_or(0, |q| q.0);
            let before = prev
                .and_then(|p| p.screens.iter().find(|x| x["key"] == k))
                .and_then(|x| x["keeps"].as_u64());
            if before.is_some_and(|b| (now as u64) > b) {
                out.raised.push(json!({"key": k, "tag": sc["tag"], "keeps": now, "was": before, "enemy": sc["enemy"], "why": sc["why"]}));
            }
        }
    }
    // EVERY BORDER THE DUE WAR OPENS, said per border (the declaration check reads the same
    // need): its hold need, the divisions standing there, what the allocation holds there and
    // what it released to it; short of its need with the army spent, one `war_due_short` row
    // names each border's need and standing and the operation's attack ratio on the remainder
    // (the plan's latest date or the planner decides: never silently short). THE TARGET'S BORDER
    // TOO (a war bed: at the declaration the Polish border stood at 20 of its war need of 42, one
    // state at 0 of 6, and no row said so; two states were lost on the second day): its segments'
    // war need is a hold the allocation fills before the attack, and what it holds there counts the
    // operation's own divisions standing on each segment; the row is per segment
    let mut short_borders: Vec<Value> = Vec::new();
    let mut due_tags: Vec<&String> = ap.war_due.iter().collect();
    due_tags.sort();
    for t in due_tags {
        let segs: Vec<usize> = (0..m.segments.len())
            .filter(|i| &m.segments[*i].tag == t)
            .collect();
        if segs.is_empty() {
            continue;
        }
        let target = ap.focus.contains(t);
        let need_at = |i: &usize| {
            need_of
                .get(i)
                .map_or_else(|| hold_need(&m.segments[*i]).0, |n| n.0)
        };
        // the operation's divisions standing on a target segment hold it (never counted on a
        // border the operation does not attack: they leave it at the war hour)
        let claimed_here = |i: &usize| {
            if target {
                m.segments[*i]
                    .own
                    .iter()
                    .filter(|d| {
                        let id = &w.divs[**d].id;
                        claims.contains_key(id) && !out.front.contains_key(id)
                    })
                    .count()
            } else {
                0
            }
        };
        let held_at = |i: &usize| {
            quota.get(&m.segments[*i].key).map_or(0, |q| q.0 + q.1) + cov(*i) + claimed_here(i)
        };
        let need: usize = segs.iter().map(need_at).sum();
        let standing: usize = segs.iter().map(|i| m.segments[*i].own.len()).sum();
        let held: usize = segs.iter().map(held_at).sum();
        let kept: usize = segs
            .iter()
            .map(|i| kept_for.get(&m.segments[*i].key).copied().unwrap_or(0))
            .sum();
        // short per segment: a surplus on one state never covers an empty one
        let per: Vec<Value> = segs
            .iter()
            .map(|i| {
                json!([
                    m.segments[*i].key,
                    need_at(i),
                    m.segments[*i].own.len(),
                    held_at(i)
                ])
            })
            .collect();
        let short: usize = segs
            .iter()
            .map(|i| need_at(i).saturating_sub(held_at(i)))
            .sum();
        let row = json!({"tag": t, "target": target, "need": need, "standing": standing, "held": held, "kept_from_claims": kept, "short": short,
            "segments": per, "segments_are": "[segment, war need, standing, held]"});
        if short > 0 {
            short_borders.push(row.clone());
        }
        out.war_due.push(row);
    }
    if !short_borders.is_empty() {
        out.faults.push(json!({"kind": "fault", "fault": "war_due_short", "code": "war_due_short", "by": "lane:units", "borders": short_borders,
            "free": left, "attack_ratio": out.attack_ratio, "focus": ap.focus,
            "why": "a border the due war opens is short of its hold need with every free division placed: the operation attacks with the remainder at this ratio; the plan's latest date or the planner decides"}));
    }
    // the armour axis: the opened stretch the shapes gave the strongest attackers (the best-first
    // pool goes where it adds the most), else the opened stretch of the highest value
    out.armour_axis = strongest
        .map(|(_, i)| i)
        .or_else(|| {
            opened
                .iter()
                .copied()
                .max_by(|a, b| m.segments[*a].value.total_cmp(&m.segments[*b].value))
        })
        .map(|i| m.segments[i].key.clone());
    // THE MAIN AXIS AT WAR IS A PROPERTY OF THE WAR STRETCHES, NOT OF THE FREE REMAINDER (five
    // wars: armour_axis null in every allocation row; at war every division stands on a group
    // front or is claimed by an operation, the pool is empty and no stretch opens): with none
    // from the pool, each stretch at war is scored by what its breakthrough wins (its value)
    // times the odds of ALL our divisions standing on it against its foes; an odds the read
    // cannot give (no division or foe read there) scores nothing. A row names the inputs.
    if out.armour_axis.is_none() {
        let war: Vec<usize> = (0..m.segments.len())
            .filter(|i| m.segments[*i].relation == Relation::War)
            .collect();
        let all: BTreeMap<String, (usize, usize)> = war
            .iter()
            .map(|i| {
                (
                    m.segments[*i].key.clone(),
                    (m.segments[*i].own.len().saturating_sub(cov(*i)), 0),
                )
            })
            .collect();
        let scored: Vec<(usize, f64, f64)> = stretches_of(&war, &all)
            .iter()
            .filter(|st| !st.holders.is_empty())
            .map(|st| {
                let p = stretch_rate(st, &[], None, gr, sp).2;
                (st.seg, st.value, if p.is_finite() { p } else { 0.0 })
            })
            .collect();
        let best = scored
            .iter()
            .filter(|x| x.1 * x.2 > 0.0)
            .max_by(|a, b| (a.1 * a.2).total_cmp(&(b.1 * b.2)).then(b.0.cmp(&a.0)));
        out.armour_axis = best.map(|x| m.segments[x.0].key.clone());
        if !scored.is_empty() {
            out.decisions.push(json!({"kind": "main_axis", "chosen": out.armour_axis, "source": "war stretches from all divisions standing on them (no stretch opened from the free pool)",
                "scored": scored.iter().map(|(i, v, p)| json!({"stretch": m.segments[*i].key, "value": v, "odds": p, "standing": m.segments[*i].own.len()})).collect::<Vec<_>>(),
                "reason": "the breakthrough's value times its odds with every division standing there"}));
        }
    }
    // ---- divisions onto quotas: keep tasks first, then nearest, infantry holds, armour attacks
    let mut room_hold: HashMap<String, usize> =
        quota.iter().map(|(k, q)| (k.clone(), q.0)).collect();
    let mut room_att: HashMap<String, usize> =
        quota.iter().map(|(k, q)| (k.clone(), q.1)).collect();
    let mut taken: HashSet<usize> = HashSet::new();
    if let Some(p) = prev {
        for &i in &free {
            let id = &w.divs[i].id;
            // a hold the division cannot reach is not kept (it was given before the way closed)
            let reaches = |s: &String, hops: &mut Hops| {
                m.by_key.get(s).is_none_or(|k| {
                    !hops.cut_off(w.divs[i].state, m.segments[*k].own_state)
                        && in_stretch(&w.divs[i].id, m.segments[*k].own_state)
                })
            };
            match p.task.get(id) {
                Some(Task::Hold(s))
                    if room_hold.get(s).copied().unwrap_or(0) > 0 && reaches(s, &mut hops) =>
                {
                    *room_hold.get_mut(s).unwrap() -= 1;
                    out.task.insert(id.clone(), Task::Hold(s.clone()));
                    taken.insert(i);
                }
                Some(Task::Attack(s))
                    if room_att.get(s).copied().unwrap_or(0) > 0 && w.role(i).attacks() =>
                {
                    *room_att.get_mut(s).unwrap() -= 1;
                    out.task.insert(id.clone(), Task::Attack(s.clone()));
                    taken.insert(i);
                }
                // an attacker whose attack was dropped holds where it stands when the hold has room
                Some(Task::Attack(s)) if room_hold.get(s).copied().unwrap_or(0) > 0 => {
                    *room_hold.get_mut(s).unwrap() -= 1;
                    out.task.insert(id.clone(), Task::Hold(s.clone()));
                    taken.insert(i);
                }
                _ => {}
            }
        }
    }
    // holds: segments by threat, with an operation the other borders' screens first (they take
    // the divisions standing on them before the operation's holds take the nearest of the
    // rest: a replayed bed without known distances gave a screened state's every division to
    // the operation's holds); candidates nearest first, infantry before fast
    let mut by_screen = order.clone();
    by_screen.sort_by_key(|i| focused && focus(&m.segments[*i]));
    for &si in &by_screen {
        let s = &m.segments[si];
        let mut room = room_hold.get(&s.key).copied().unwrap_or(0);
        if room == 0 {
            continue;
        }
        let mut cand: Vec<(u32, bool, usize)> = Vec::new();
        for &i in free.iter().filter(|i| !taken.contains(i)) {
            // never a division that cannot march there (it would walk for the whole war), nor one
            // a cut-off stretch keeps for a hold outside its stretch (the lane's guard drops it)
            if !hops.cut_off(w.divs[i].state, s.own_state) && in_stretch(&w.divs[i].id, s.own_state)
            {
                cand.push((
                    hops.between(w.divs[i].state, s.own_state),
                    w.divs[i].fast,
                    i,
                ));
            }
        }
        cand.sort();
        for (_, _, i) in cand {
            if room == 0 {
                break;
            }
            taken.insert(i);
            room -= 1;
            out.task
                .insert(w.divs[i].id.clone(), Task::Hold(s.key.clone()));
        }
        room_hold.insert(s.key.clone(), room);
    }
    // attacks: the armour axis first takes the fast divisions
    let mut att_order: Vec<usize> = opened.clone();
    att_order.sort_by_key(|i| Some(&m.segments[*i].key) != out.armour_axis.as_ref());
    for &si in &att_order {
        let s = &m.segments[si];
        let axis = Some(&s.key) == out.armour_axis.as_ref();
        let mut room = room_att.get(&s.key).copied().unwrap_or(0);
        // a division whose role never attacks (security) holds and guards only
        let mut cand: Vec<(bool, u32, usize)> = free
            .iter()
            .filter(|i| !taken.contains(i) && w.role(**i).attacks())
            .map(|&i| {
                (
                    axis != w.divs[i].fast,
                    hops.between(w.divs[i].state, s.own_state),
                    i,
                )
            })
            .collect();
        cand.sort();
        for (_, _, i) in cand {
            if room == 0 {
                break;
            }
            taken.insert(i);
            room -= 1;
            out.task
                .insert(w.divs[i].id.clone(), Task::Attack(s.key.clone()));
        }
    }
    // reserve: behind the valuable segment with the weakest defence, among the places the
    // reserve can reach: A RESERVE NEVER GOES WHERE IT CANNOT MARCH (a live run: 80 moves in two
    // game years, every army sent to a cut-off part it could not reach over own land, each one
    // "Verified", the armies never there): a segment most of the free divisions are cut off from
    // is no reserve place (the cut-off part's own holder answers its need)
    // (with no division free, the reserve's reach is judged from every own division: never a
    // place cut off from them, which an empty free set would admit as reachable by nobody)
    let mut reserve_free: Vec<usize> = free
        .iter()
        .copied()
        .filter(|i| !taken.contains(i))
        .collect();
    if reserve_free.is_empty() {
        reserve_free = (0..w.divs.len()).collect();
    }
    let reachable: BTreeSet<usize> = must
        .iter()
        .copied()
        .filter(|j| {
            let st = m.segments[*j].own_state;
            let cut = reserve_free
                .iter()
                .filter(|i| hops.cut_off(w.divs[**i].state, st))
                .count();
            cut * 2 <= reserve_free.len()
        })
        .collect();
    let reserve_at = must
        .iter()
        .filter(|j| reachable.contains(j))
        .min_by(|a, b| {
            let (x, y) = (&m.segments[**a], &m.segments[**b]);
            (x.defend.p - 0.01 * x.value).total_cmp(&(y.defend.p - 0.01 * y.value))
        })
        .map(|i| m.segments[*i].key.clone())
        .or_else(|| {
            m.segments
                .iter()
                .find(|s| {
                    reserve_free
                        .iter()
                        .filter(|i| hops.cut_off(w.divs[**i].state, s.own_state))
                        .count()
                        * 2
                        <= reserve_free.len()
                })
                .map(|s| s.key.clone())
        });
    let reach_key = |k: &String| {
        m.by_key
            .get(k)
            .is_some_and(|j| !must.contains(j) || reachable.contains(j))
    };
    // the reserve stays where it stood unless the new place is weaker by more than the band
    // A RESERVE MOVE MUST BE WORTH ITS MARCH (campaign game 6: the enemy read across two
    // stretches of one border swapped every 1-3 days and the same reserve of 53-56 divisions
    // marched 42 -> 978 -> 42 -> 978 -> 42 for 30 days before the war): a new place moves the
    // reserve only once it stayed the weaker for as long as the march there takes; a place
    // gone from the front, or a march not read, moves it at once
    let mut reserve_move = None;
    let reserve_at = match (
        prev.and_then(|p| p.reserve_at.clone()).filter(reach_key),
        reserve_at,
    ) {
        (Some(old), Some(new)) if old != new => {
            let seg = |k: &str| m.by_key.get(k).map(|i| &m.segments[*i]);
            match (seg(&old), seg(&new)) {
                (Some(so), Some(sn)) if so.defend.p - sn.defend.p <= ap.quota_hysteresis => {
                    Some(old)
                }
                (Some(so), Some(sn)) => {
                    let since = prev
                        .and_then(|p| p.reserve_move.as_ref())
                        .filter(|(k, _)| *k == new)
                        .map_or(hour, |(_, h)| *h);
                    match w.reserve_hours(so.own_state, sn.own_state) {
                        Some(march) if ((hour - since) as f64) < march => {
                            reserve_move = Some((new.clone(), since));
                            Some(old)
                        }
                        _ => Some(new),
                    }
                }
                _ => Some(new),
            }
        }
        (_, new) => new,
    };
    out.reserve_move = reserve_move;
    out.reserve_at = reserve_at.clone();
    for &i in &free {
        if !taken.contains(&i) {
            if let Some(r) = &reserve_at {
                out.task
                    .insert(w.divs[i].id.clone(), Task::Reserve(r.clone()));
            }
        }
    }
    out.quota = quota;
    out.moved = match prev {
        Some(p) => out
            .task
            .iter()
            .filter(|(d, t)| p.task.get(*d).is_some_and(|q| q != *t))
            .count(),
        None => 0,
    };
    out
}

// ------------------------------------------------------------------ operation shapes

/// The operational shapes compared on each enemy front with the same odds: every line division
/// of the front attacking everywhere, the free force concentrated on the best stretches, two
/// spearheads closing on the stretches between them, or holding (no losses, planning grows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Shape {
    Broad,
    Spearhead,
    Encirclement,
    Hold,
    /// the force of a later attack assigned now while its planning grows (an attack worth
    /// nothing at once and worth more once planned and massed): it attacks when the odds reach
    /// the line (control's army check) or is dropped when its later value no longer pays
    Prepare,
}

impl Shape {
    pub const ALL: [Shape; 5] = [
        Shape::Broad,
        Shape::Spearhead,
        Shape::Encirclement,
        Shape::Hold,
        Shape::Prepare,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Shape::Broad => "broad",
            Shape::Spearhead => "spearhead",
            Shape::Encirclement => "encirclement",
            Shape::Hold => "hold",
            Shape::Prepare => "prepare",
        }
    }

    pub fn parse(s: &str) -> Option<Shape> {
        Shape::ALL.into_iter().find(|x| x.name() == s)
    }
}

/// What the shapes are scored with (plan `units.shapes`; each key optional).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeParams {
    /// the shapes the allocator may choose (default all)
    pub allowed: Vec<Shape>,
    /// days over which the shapes are compared
    pub horizon_days: f64,
    /// days a won attack takes to carry a stretch's value
    pub days_per_stretch: f64,
    /// divisions' worth lost per attacking division and day of a losing attack (times 1 - p)
    pub loss_rate: f64,
    /// one division in value units (victory points and states across)
    pub division_value: f64,
    /// share of the enemy divisions between two closing spearheads counted as cut off
    pub pocket_share: f64,
    /// the most spearheads of the concentrated shape
    pub spearheads: usize,
    /// the planning an attack waits for when holding, and the planning gained per day
    pub planning_ready: f64,
    pub planning_per_day: f64,
}

impl Default for ShapeParams {
    fn default() -> Self {
        ShapeParams {
            allowed: Shape::ALL.to_vec(),
            horizon_days: 14.0,
            days_per_stretch: 7.0,
            loss_rate: 0.05,
            division_value: 1.0,
            pocket_share: 0.5,
            spearheads: 2,
            planning_ready: 0.3,
            planning_per_day: 0.03,
        }
    }
}

impl ShapeParams {
    /// whether the allocator may choose `s`: a preparation is a hold that funds the later
    /// attack, so a plan that allows holding allows it unless it names its own list with it
    pub fn may(&self, s: Shape) -> bool {
        self.allowed.contains(&s) || s == Shape::Prepare && self.allowed.contains(&Shape::Hold)
    }

    pub fn from_plan(plan: &Value) -> ShapeParams {
        let d = ShapeParams::default();
        let a = &plan["units"]["shapes"];
        let f = |k: &str, x: f64| a[k].as_f64().unwrap_or(x);
        let allowed: Vec<Shape> = a["allowed"]
            .as_array()
            .map(|v| {
                v.iter()
                    .filter_map(|x| x.as_str().and_then(Shape::parse))
                    .collect()
            })
            .unwrap_or_default();
        ShapeParams {
            allowed: if allowed.is_empty() {
                d.allowed.clone()
            } else {
                allowed
            },
            horizon_days: f("horizon_days", d.horizon_days).max(1.0),
            days_per_stretch: f("days_per_stretch", d.days_per_stretch).max(0.5),
            loss_rate: f("loss_rate", d.loss_rate).max(0.0),
            division_value: f("division_value", d.division_value).max(0.0),
            pocket_share: f("pocket_share", d.pocket_share).clamp(0.0, 1.0),
            spearheads: a["spearheads"]
                .as_u64()
                .map(|x| x as usize)
                .unwrap_or(d.spearheads)
                .max(1),
            planning_ready: f("planning_ready", d.planning_ready).max(0.0),
            planning_per_day: f("planning_per_day", d.planning_per_day).max(1e-6),
        }
    }
}

/// One stretch of a front as the shapes see it.
struct Stretch {
    seg: usize,
    /// the divisions holding it, as fighters (those standing there first, the rest a line
    /// division each)
    holders: Vec<Fighter>,
    foes: Vec<Fighter>,
    /// what a later attack meets: the enemy charged here once the wait let its free mass come
    foes_later: Vec<Fighter>,
    /// one enemy division here as a fighter
    foe: Fighter,
    /// what the enemy (with its faction) adds here a day: its measured growth in this stretch's
    /// share of its charge (None: unread)
    grow: Option<f64>,
    /// a plan stands on the holders and their army does not move (planning grows)
    plan_stands: bool,
    /// an offensive of the holders' armies is executing here (a preparation stops it)
    moving: bool,
    /// the enemy's free mass beyond its charge (the reader's worst case), this stretch's share
    /// by charge: what a wait is priced against when the enemy's growth is unread
    worst_extra: Option<usize>,
    /// a foe division's value against one of ours here (its war's ended battles)
    side: f64,
    ground: Ground,
    value: f64,
    /// the divisions that can fight here at once: the battle width of its contact provinces over
    /// a division's width (more only stack behind the line and travel)
    fits: usize,
}

/// One attack as the shapes price it: the attackers (the best engage first, the rest are depth),
/// the foes there, the ground (planning included), a foe division's value against ours, what
/// the stretch is worth and the divisions its width engages at once.
pub struct Fight<'a> {
    pub attackers: &'a [Fighter],
    pub foes: &'a [Fighter],
    pub ground: Ground,
    pub side: f64,
    pub value: f64,
    pub fits: usize,
}

/// The value currency of every attack decision, per day: (progress toward the enemy's surrender
/// in value units, divisions' worth lost, attack p). Over a horizon of h days an attack is worth
/// h x (progress - losses); a stop, a hold or a wait is priced in the same currency.
pub fn fight_rate(f: &Fight, gr: &GroundRules, sp: &ShapeParams) -> (f64, f64, f64) {
    if f.attackers.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let o = odds::closed_form(
        f.attackers,
        f.foes,
        &f.ground,
        &GroundRules {
            foe_value: f.side,
            ..gr.clone()
        },
    );
    let progress = f.value * o.p * (o.ratio.min(4.0) / 4.0) / sp.days_per_stretch;
    // casualties are taken in the width that fights (the depth relieves it, it does not add a
    // second line of losses): the engaged divisions lose at the losing odds
    let loss = f.attackers.len().min(f.fits.max(1)) as f64
        * (1.0 - o.p)
        * sp.loss_rate
        * sp.division_value;
    (progress, loss, o.p)
}

/// Per day: (progress toward the enemy's surrender, divisions' worth lost, attack p) of the
/// stretch's holders plus `extra` attacking, at `planning` when given.
fn stretch_rate(
    st: &Stretch,
    extra: &[Fighter],
    planning: Option<f64>,
    gr: &GroundRules,
    sp: &ShapeParams,
) -> (f64, f64, f64) {
    let mut g = st.ground;
    if let Some(p) = planning {
        g.planning = g.planning.max(p);
    }
    // the divisions that attack are the real ones: their template's attack, strength, org and
    // supply (armour where it is placed counts as armour)
    let att: Vec<Fighter> = st.holders.iter().chain(extra.iter()).copied().collect();
    fight_rate(
        &Fight {
            attackers: &att,
            foes: &st.foes,
            ground: g,
            side: st.side,
            value: st.value,
            fits: st.fits,
        },
        gr,
        sp,
    )
}

fn stretch_net(
    st: &Stretch,
    extra: &[Fighter],
    planning: Option<f64>,
    gr: &GroundRules,
    sp: &ShapeParams,
) -> f64 {
    let (g, l, _) = stretch_rate(st, extra, planning, gr, sp);
    g - l
}

/// A scored candidate: the stretches it attacks with their extra attackers.
#[derive(Clone, Debug)]
struct Candidate {
    shape: Shape,
    /// (index into the front's stretches, extra attackers)
    attack: Vec<(usize, usize)>,
    /// the extra attackers' figures per entry of `attack`
    att: Vec<Vec<Fighter>>,
    value: f64,
    progress: f64,
    losses: f64,
    pocket: f64,
    /// the stretches a pocket closes on
    pocketed: Vec<usize>,
}

/// The extra attackers of `pool` spread over the stretches `set` (each at least `min_each`
/// while the pool lasts), the rest by net value per division added; what adds nothing stays back.
/// DEPTH IS FORCE (the recorded western hours of a campaign: 235 divisions against 72 to 84
/// charged, every French stretch held by 11 line divisions at its width of 10, so no attacker
/// could be added and the attack stayed 11 against 17 to 20 at p 0.22 to 0.32 while 120 divisions
/// stood in reserve): the width a stretch can engage at once is filled by the best of its holders
/// and attackers (the odds engage the best first), the rest are its depth and relief (the odds'
/// depth term, fitted on recorded battles); only the plan's attack cap bounds one stretch. A
/// small step can lose where a larger one wins (more attackers at low odds first add losses), so
/// each step weighs sizes up to the stretch's room and takes the best value per division.
#[allow(clippy::too_many_arguments)]
fn fill(
    sts: &[Stretch],
    set: &[usize],
    pool: &[Fighter],
    min_each: usize,
    cap: usize,
    planning: Option<f64>,
    gr: &GroundRules,
    sp: &ShapeParams,
) -> Vec<(usize, Vec<Fighter>)> {
    // the pool is best first: each step hands its next divisions to the stretch where they add
    // the most, so the strongest (armour) go where they are worth most
    let mut ex: Vec<Vec<Fighter>> = vec![Vec::new(); set.len()];
    let mut next = 0;
    let room = |i: usize| cap.saturating_sub(sts[i].holders.len());
    for (e, &i) in ex.iter_mut().zip(set) {
        let a = min_each.min(pool.len() - next).min(room(i));
        e.extend_from_slice(&pool[next..next + a]);
        next += a;
    }
    let step = (pool.len() / 32).max(1);
    while next < pool.len() {
        // (stretch, size, value per division)
        let mut best: Option<(usize, usize, f64)> = None;
        for (k, &i) in set.iter().enumerate() {
            let base = stretch_net(&sts[i], &ex[k], planning, gr, sp);
            let mut size = step;
            loop {
                let size_k = size
                    .min(pool.len() - next)
                    .min(room(i).saturating_sub(ex[k].len()));
                if size_k == 0 {
                    break;
                }
                let with: Vec<Fighter> = ex[k]
                    .iter()
                    .chain(pool[next..next + size_k].iter())
                    .copied()
                    .collect();
                let d = (stretch_net(&sts[i], &with, planning, gr, sp) - base) / size_k as f64;
                if d > 1e-9 && best.is_none_or(|b| d > b.2) {
                    best = Some((k, size_k, d));
                }
                if size_k < size {
                    break;
                }
                size *= 2;
            }
        }
        let Some((k, n, _)) = best else { break };
        // the best value per division may need the larger size, but the pool is handed out a
        // step at a time so another stretch can take the next step where it adds more
        let n = n.min(step.max(1));
        ex[k].extend_from_slice(&pool[next..next + n]);
        next += n;
    }
    set.iter().copied().zip(ex).collect()
}

fn score(
    shape: Shape,
    sts: &[Stretch],
    attack: Vec<(usize, Vec<Fighter>)>,
    pocketed: Vec<usize>,
    planning: Option<f64>,
    gr: &GroundRules,
    sp: &ShapeParams,
) -> Candidate {
    let (mut progress, mut losses) = (0.0, 0.0);
    let mut ps: Vec<f64> = Vec::new();
    for (i, f) in &attack {
        let (g, l, p) = stretch_rate(&sts[*i], f, planning, gr, sp);
        progress += g;
        losses += l;
        ps.push(p);
    }
    // enemy divisions between two closing spearheads count once, at the chance both arms win
    let pocket = if pocketed.is_empty() {
        0.0
    } else {
        let cut: f64 = pocketed.iter().map(|i| sts[*i].foes.len() as f64).sum();
        ps.iter().product::<f64>() * cut * sp.pocket_share * sp.division_value
    };
    let h = sp.horizon_days;
    Candidate {
        shape,
        attack: attack.iter().map(|(i, f)| (*i, f.len())).collect(),
        att: attack.into_iter().map(|(_, f)| f).collect(),
        value: h * (progress - losses) + pocket,
        progress: h * progress,
        losses: h * losses,
        pocket,
        pocketed,
    }
}

/// The attacking candidates of one front with `pool` extra attackers, at `planning` when given.
#[allow(clippy::too_many_arguments)]
fn attack_candidates(
    sts: &[Stretch],
    pool: &[Fighter],
    cap: usize,
    planning: Option<f64>,
    hops: &mut Hops,
    own: &[StateId],
    gr: &GroundRules,
    sp: &ShapeParams,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    let all: Vec<usize> = (0..sts.len()).collect();
    if all.is_empty() {
        return out;
    }
    // broad: every stretch attacks, holders with it, the free force spread over all
    out.push(score(
        Shape::Broad,
        sts,
        fill(sts, &all, pool, 1, cap, planning, gr, sp),
        Vec::new(),
        planning,
        gr,
        sp,
    ));
    // the stretches ranked by what one spearhead of the whole pool makes of them
    let mut rank: Vec<(f64, usize)> = all
        .iter()
        .map(|&i| {
            (
                stretch_net(&sts[i], &pool[..pool.len().min(cap)], planning, gr, sp),
                i,
            )
        })
        .collect();
    rank.sort_by(|a, b| b.0.total_cmp(&a.0));
    // spearheads: the best one, two, ... stretches take the free force, the rest hold
    let mut best_spear: Option<Candidate> = None;
    for k in 1..=sp.spearheads.min(sts.len()) {
        let set: Vec<usize> = rank.iter().take(k).map(|x| x.1).collect();
        let c = score(
            Shape::Spearhead,
            sts,
            fill(sts, &set, pool, 1, cap, planning, gr, sp),
            Vec::new(),
            planning,
            gr,
            sp,
        );
        if best_spear.as_ref().is_none_or(|b| c.value > b.value) {
            best_spear = Some(c);
        }
    }
    out.extend(best_spear);
    // encirclement: two spearheads with stretches between them on the map (on a shortest path
    // between the two), the pocket the enemy divisions there
    let top: Vec<usize> = rank.iter().take(6).map(|x| x.1).collect();
    let mut best_ring: Option<Candidate> = None;
    for (x, &a) in top.iter().enumerate() {
        for &b in &top[x + 1..] {
            let ab = hops.between(Some(own[a]), own[b]);
            if ab >= 64 {
                continue;
            }
            let between: Vec<usize> = all
                .iter()
                .copied()
                .filter(|&c| c != a && c != b && own[c] != own[a] && own[c] != own[b])
                .filter(|&c| {
                    hops.between(Some(own[a]), own[c]) + hops.between(Some(own[c]), own[b]) == ab
                })
                .collect();
            if between.is_empty() {
                continue;
            }
            let c = score(
                Shape::Encirclement,
                sts,
                fill(sts, &[a, b], pool, 1, cap, planning, gr, sp),
                between,
                planning,
                gr,
                sp,
            );
            if best_ring.as_ref().is_none_or(|r| c.value > r.value) {
                best_ring = Some(c);
            }
        }
    }
    out.extend(best_ring);
    out
}

/// The shapes of one front scored, the best allowed first: (best, runner-up, every candidate,
/// the wait's inputs at war).
/// WAITING COSTS WHAT IT COSTS (bed 677fb02a-1403: Hold won 1121 of 1129 runs, valued with the best
/// later attack at full planning against today's enemy; the unit tests' weak enemies were then
/// still held rather than attacked, by under 2 %): before the war (`at_war` false) the shapes are
/// scored at the planning the dated war will have and holding is worth nothing (no attack is made
/// by not preparing one: planning is built before the war). At war holding is worth the best
/// attack made once the planning it lacks is reached, and only where that planning can grow: a
/// plan stands on the front's divisions and the army does not move. That later attack meets what
/// the wait gives the enemy, all read: its free mass arrives (`foes_later`), it and its faction
/// add what the enemy reader measured them adding a day over the wait (mobilisation and
/// reinforcement, net of losses), and it digs in (the odds' entrenched defender). It is counted
/// over what is left of the horizon. An enemy whose growth is unread is UNKNOWN: the wait is not
/// credited (it counts against the wait, never for it).
#[allow(clippy::too_many_arguments)]
fn choose_shape(
    sts: &[Stretch],
    own: &[StateId],
    pool: &[Fighter],
    cap: usize,
    hops: &mut Hops,
    gr: &GroundRules,
    sp: &ShapeParams,
    at_war: bool,
) -> (Candidate, Option<Candidate>, Vec<Candidate>, Option<Value>) {
    let hold = || Candidate {
        shape: Shape::Hold,
        attack: Vec::new(),
        att: Vec::new(),
        value: 0.0,
        progress: 0.0,
        losses: 0.0,
        pocket: 0.0,
        pocketed: Vec::new(),
    };
    let mut cands;
    let mut wait_row = None;
    if at_war {
        cands = attack_candidates(sts, pool, cap, None, hops, own, gr, sp);
        let plan_now = sts.iter().map(|s| s.ground.planning).fold(0.0, f64::max);
        let wait = ((sp.planning_ready - plan_now) / sp.planning_per_day).max(0.0);
        let plan_stands = sts.iter().any(|s| s.plan_stands);
        let grow: Option<f64> = sts.iter().map(|s| s.grow).sum();
        // AN UNREAD GROWTH COUNTS AGAINST THE WAIT, IT DOES NOT FORBID IT (replayed war beds: every
        // remaining hold was this UNKNOWN; the live beds read no growth in 421 of 497 shape rows):
        // with any growth on the front unread, the wait is priced as if the enemy's whole free
        // mass (its worst case beyond the charge) arrived meanwhile, each stretch its share
        let added = |s: &Stretch| match grow {
            Some(_) => (s.grow.unwrap_or(0.0) * wait).round().max(0.0) as usize,
            None => s.worst_extra.unwrap_or(0),
        };
        let worst_read = sts.iter().all(|s| s.worst_extra.is_some());
        // A PREPARATION IS FUNDED (the recorded western hour 1940.05.30: the attack on the main
        // enemy was worth nothing at once, the wait was credited only when a plan stood, and no
        // plan ever stood because no force was given to it: a deadlock). The later attack, at the
        // planning ready and against the enemy the wait lets arrive, grow and dig in, is priced
        // now; its force is assigned now (the plan is drawn on it and its planning grows), and it
        // is weighed against attacking at once and against the offensive already moving (which
        // stops: its planning starts again). It ends: control's army check starts it when the
        // odds reach the line, or a later hour drops it with the numeric reason in this row.
        let moving = sts.iter().any(|s| s.moving);
        let attack_now = cands
            .iter()
            .filter(|c| c.shape != Shape::Hold && sp.may(c.shape))
            .map(|c| c.value)
            .fold(f64::NEG_INFINITY, f64::max);
        let mut later_best: Option<f64> = None;
        let (later, why) = if wait <= 0.0 {
            (
                None,
                "the planning is ready now: waiting gains nothing".to_string(),
            )
        } else if grow.is_none() && !worst_read {
            (None, "UNKNOWN: the enemy's growth is unread and so is its worst case (no estimate reached its segments): the wait is not credited".to_string())
        } else {
            let later_sts: Vec<Stretch> = sts
                .iter()
                .map(|s| {
                    let mut foes = s.foes_later.clone();
                    foes.resize(foes.len() + added(s), s.foe);
                    Stretch {
                        foes,
                        holders: s.holders.clone(),
                        foes_later: Vec::new(),
                        ground: Ground {
                            entrenched: true,
                            ..s.ground
                        },
                        ..*s
                    }
                })
                .collect();
            let all: Vec<Candidate> = attack_candidates(
                &later_sts,
                pool,
                cap,
                Some(sp.planning_ready),
                hops,
                own,
                gr,
                sp,
            )
            .into_iter()
            .filter(|c| c.shape != Shape::Hold && sp.may(c.shape))
            .collect();
            later_best = all.iter().map(|c| c.value).reduce(f64::max);
            let best = all
                .into_iter()
                .filter(|c| c.value > 0.0)
                .max_by(|a, b| a.value.total_cmp(&b.value));
            let why = match (&best, later_best) {
                (Some(_), _) if grow.is_none() => "the best attack once the planning is ready, against the enemy's whole free mass arriving meanwhile (its growth UNKNOWN, counted against): its force is assigned now".to_string(),
                (Some(_), _) => "the best attack once the planning is ready, against the enemy the wait lets arrive, grow and dig in: its force is assigned now".to_string(),
                (None, Some(v)) => format!("dropped: the attack once planned is worth {v:.2} against the enemy after the wait (no gain)"),
                (None, None) => "dropped: no attack shape is allowed on this front".to_string(),
            };
            (best, why)
        };
        // LIKE WITH LIKE: an attack now is worth its horizon's value over the horizon; a prepared
        // one the same over the wait and its horizon, so per day elapsed it is worth h / (h + wait)
        // of its value (the recorded war beds: the planning lead of 15 days against a 14-day
        // horizon left every preparation worth 0: 143 of 198 replayed war decisions held)
        let f = sp.horizon_days / (sp.horizon_days + wait);
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        let prepare = later.as_ref().map(|c| Candidate {
            shape: Shape::Prepare,
            attack: c.attack.clone(),
            att: c.att.clone(),
            value: c.value * f,
            progress: c.progress * f,
            losses: c.losses * f,
            pocket: c.pocket * f,
            pocketed: c.pocketed.clone(),
        });
        wait_row = Some(
            json!({"wait_days": r2(wait), "go_in_days": later.as_ref().map(|_| r2(wait)), "planning_now": r2(plan_now), "planning_ready": r2(sp.planning_ready),
            "planning_a_day": sp.planning_per_day, "plan_stands": plan_stands, "offensive_moving": moving, "enemy_growth_a_day": grow.map(r2),
            "growth_priced_at": if grow.is_some() { "read" } else if worst_read { "UNKNOWN: priced at the enemy's worst case beyond its charge" } else { "UNKNOWN: not priced, its worst case is unread too" },
            "foes_now": sts.iter().map(|s| s.foes.len()).sum::<usize>(), "foes_after_wait": sts.iter().map(|s| s.foes_later.len() + added(s)).sum::<usize>(),
            "entrenched_after_wait": true, "horizon_share": r2(f), "credited": later.is_some(), "later_value": later_best.map(r2),
            "prepare_value": prepare.as_ref().map(|c| r2(c.value)), "attack_now_value": attack_now.is_finite().then(|| r2(attack_now)),
            "prepare_force": prepare.as_ref().map(|c| c.attack.iter().map(|(_, n)| n).sum::<usize>()), "why": why}),
        );
        cands.push(hold());
        if let Some(c) = prepare {
            cands.push(c);
        }
    } else {
        let ready = sts
            .iter()
            .map(|s| s.ground.planning)
            .fold(sp.planning_ready, f64::max);
        cands = attack_candidates(sts, pool, cap, Some(ready), hops, own, gr, sp);
        cands.push(hold());
    }
    // a tie goes to holding: an attack worth no more than standing still is not made
    cands.sort_by(|a, b| {
        b.value
            .total_cmp(&a.value)
            .then((a.shape != Shape::Hold).cmp(&(b.shape != Shape::Hold)))
    });
    let mut allowed: Vec<Candidate> = cands.iter().filter(|c| sp.may(c.shape)).cloned().collect();
    if allowed.is_empty() {
        // a forced shape this front cannot take (no pocket to close): holding
        allowed = cands
            .iter()
            .filter(|c| c.shape == Shape::Hold)
            .cloned()
            .collect();
    }
    let best = allowed.remove(0);
    let runner = (!allowed.is_empty()).then(|| allowed.remove(0));
    (best, runner, cands, wait_row)
}

// ------------------------------------------------------------------ command structure

#[derive(Clone, Debug, PartialEq)]
pub enum StructOrder {
    /// merge the first army into the second
    Merge { from: String, into: String },
    /// move the divisions out of an over-limit army into another with room
    Detach {
        from: String,
        into: String,
        divisions: Vec<String>,
    },
    /// a new army group of these armies
    Group { armies: Vec<String> },
    /// these armies join an existing army group (the game's own assign command)
    Join { armies: Vec<String>, group: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StructPlan {
    pub orders: Vec<(StructOrder, String)>,
    pub needed_armies: usize,
    pub needed_groups: usize,
    /// (armies above need, divisions over limits, armies without a group): strictly lower after
    /// the orders are applied
    pub potential_before: (usize, usize, usize),
    pub kept: Vec<(String, String)>,
}

/// The potential every structure order lowers.
pub fn potential(w: &World, task_armies: &BTreeSet<String>) -> (usize, usize, usize) {
    let line: Vec<_> = w
        .armies
        .iter()
        .filter(|a| !task_armies.contains(&a.name) && !a.divs.is_empty())
        .collect();
    let divs: usize = line.iter().map(|a| a.divs.len()).sum();
    let limit = line
        .iter()
        .map(|a| a.limit as usize)
        .max()
        .unwrap_or(24)
        .max(1);
    let needed = divs.div_ceil(limit);
    let over: usize = w
        .armies
        .iter()
        .map(|a| a.divs.len().saturating_sub(a.limit as usize))
        .sum();
    let ungrouped = line.iter().filter(|a| a.group.is_none()).count();
    (line.len().saturating_sub(needed), over, ungrouped)
}

/// The formed covers: an army most of whose divisions the allocation holds on a border. Such an
/// army is kept out of the structure (never joined to a group, merged away or stripped) while
/// the hold stands, wherever it stands now: a cover formed from an operation's divisions still
/// stands on the operation's border while it marches, and its side read from where it stands
/// is the attack's (a war bed: the cover army formed 16 days before the declaration with 20 of
/// its 23 divisions held on the guarantor's border joined the attacking group "without a field
/// marshal" the next pass, the group's plan took it into the attack and the border kept 1 of
/// 10 on the declaration day). Most, not every: one division held elsewhere or not at all must
/// not hand the whole cover to the attack. A cover of the last pass (`before`) stays one while
/// any of its divisions is still held (the second war of the same bed: three cover armies kept
/// one pass were grouped into the attack the next, when divisions joined them on the march or
/// the allocation's re-run moved a hold between divisions).
pub fn cover_armies(
    w: &World,
    hold_ids: &BTreeSet<&str>,
    before: &BTreeSet<String>,
) -> Vec<String> {
    w.armies
        .iter()
        .filter(|x| {
            let held = x
                .divs
                .iter()
                .filter(|i| hold_ids.contains(w.divs[**i].id.as_str()))
                .count();
            !x.divs.is_empty()
                && (2 * held > x.divs.len() || (held > 0 && before.contains(&x.name)))
        })
        .map(|x| x.name.clone())
        .collect()
}

/// The structure orders for this picture. `task_armies` are armies kept apart for a named task
/// (a landing, a paradrop, volunteers); `busy` armies are in an offensive that a merge or a
/// detachment would disturb (never touched).
/// The armies standing mostly on a part of our land cut off from the rest: their main state (the
/// one with most of their divisions) is reached over land no other country controls by fewer of
/// our divisions than not (the cut-off border's rule). Unread land links: none (every border
/// counts as reachable).
pub fn apart_armies(w: &World, hops: &mut Hops) -> BTreeMap<String, StateId> {
    let mut out = BTreeMap::new();
    for a in w.armies.iter().filter(|a| !a.divs.is_empty()) {
        let Some((main, _)) = a
            .states
            .iter()
            .max_by(|x, y| x.1.cmp(y.1).then(y.0.cmp(x.0)))
        else {
            continue;
        };
        let cut = w
            .divs
            .iter()
            .filter(|d| hops.cut_off(d.state, *main))
            .count();
        if cut > w.divs.len() - cut {
            out.insert(a.name.clone(), *main);
        }
    }
    out
}

pub fn structure(w: &World, task_armies: &BTreeSet<String>, busy: &BTreeSet<String>) -> StructPlan {
    structure_with(w, task_armies, busy, &BTreeMap::new())
}

/// The divisions each army needs to hold its piece of the border at the enemy's force there:
/// the front model's per-segment need (at war, or if war came; the frontage when no enemy force
/// is read) summed over the border states the army stands in; an army on no border state needs
/// an even share of the whole border's need. Empty when nothing borders an enemy (then no army is a remnant).
pub fn hold_needs(w: &World, m: &crate::exec_units::front::FrontModel) -> BTreeMap<String, usize> {
    let mut per_state: BTreeMap<u32, usize> = BTreeMap::new();
    for g in &m.segments {
        // with no enemy force read, the piece's frontage (a division a province of the line)
        *per_state.entry(g.own_state).or_insert(0) +=
            g.need.max(g.need_if_war).max(g.frontage.ceil() as usize);
    }
    let total: usize = per_state.values().sum();
    let armies = w
        .armies
        .iter()
        .filter(|a| !a.divs.is_empty())
        .count()
        .max(1);
    if total == 0 {
        return BTreeMap::new();
    }
    // an army on no border state would get an even share of the whole border
    let even = total.div_ceil(armies);
    w.armies
        .iter()
        .map(|a| {
            let n: usize = a.states.keys().filter_map(|s| per_state.get(s)).sum();
            (a.name.clone(), if n == 0 { even } else { n })
        })
        .collect()
}

/// What an own state's border asks of the divisions standing in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    /// no neighbour with divisions across, and no target
    Interior,
    /// the border of a neighbour with divisions across that no operation attacks: its cover
    Screen,
    /// the border of an operation's target (or an enemy at war it attacks)
    Attack,
}

/// Each own border state's side: Attack where a segment faces one of `targets`, else Screen where
/// a segment faces a neighbour with divisions across it (seen, or expected), else nothing (interior).
pub fn state_sides(m: &FrontModel, targets: &BTreeSet<String>) -> BTreeMap<u32, Side> {
    state_sides_covering(m, targets, &BTreeSet::new())
}

/// `state_sides` where a border of `cover` (a war due, a joiner of the war) is a Screen whatever
/// stands across it: its holders never share an army with the attack.
pub fn state_sides_covering(
    m: &FrontModel,
    targets: &BTreeSet<String>,
    cover: &BTreeSet<String>,
) -> BTreeMap<u32, Side> {
    let mut out: BTreeMap<u32, Side> = BTreeMap::new();
    for s in &m.segments {
        let side = if targets.contains(&s.tag) {
            Side::Attack
        } else if cover.contains(&s.tag) || s.enemy_seen.or(s.enemy).unwrap_or(0.0) > 0.0 {
            Side::Screen
        } else {
            continue;
        };
        let e = out.entry(s.own_state).or_insert(side);
        *e = (*e).max(side);
    }
    out
}

/// An army's divisions by the side of the state each stands in.
pub fn army_side_divs(
    w: &World,
    a: &crate::exec_units::world::Army,
    sides: &BTreeMap<u32, Side>,
) -> BTreeMap<Side, Vec<usize>> {
    let mut out: BTreeMap<Side, Vec<usize>> = BTreeMap::new();
    for &d in &a.divs {
        let s = w.divs[d]
            .state
            .and_then(|s| sides.get(&s).copied())
            .unwrap_or(Side::Interior);
        out.entry(s).or_default().push(d);
    }
    out
}

/// An army's home side: the side most of its border divisions stand on (a tie is the screen's:
/// a border is never uncovered on a tie); interior when none stands on a border.
pub fn army_side(
    w: &World,
    a: &crate::exec_units::world::Army,
    sides: &BTreeMap<u32, Side>,
) -> Side {
    let by = army_side_divs(w, a, sides);
    let n = |s: Side| by.get(&s).map_or(0, Vec::len);
    match (n(Side::Attack), n(Side::Screen)) {
        (0, 0) => Side::Interior,
        (a, s) if a > s => Side::Attack,
        _ => Side::Screen,
    }
}

/// The own states this allocation holds as cover: the states of its screens (every border off
/// the operation's focus, hostile or neutral) less the states of a focused border (a state facing
/// the target attacks). None before any focus: no cover side was decided.
pub fn cover_states(a: &Allocation, m: &FrontModel) -> Option<BTreeSet<StateId>> {
    if a.focus.is_empty() {
        return None;
    }
    let focus: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|s| a.focus.contains(&s.tag))
        .map(|s| s.own_state)
        .collect();
    let keys: BTreeSet<&str> = a
        .screens
        .iter()
        .filter(|s| s["side"] != "friendly")
        .filter_map(|s| s["key"].as_str())
        .collect();
    Some(
        m.segments
            .iter()
            .filter(|s| keys.contains(s.key.as_str()) && !focus.contains(&s.own_state))
            .map(|s| s.own_state)
            .collect(),
    )
}

/// The groups that hold both an attacking army and a covering one (each army judged by its own
/// divisions): a group front would take the cover along with the attack.
pub fn mixed_groups(w: &World, sides: &BTreeMap<u32, Side>) -> BTreeSet<String> {
    let mut seen: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for a in w.armies.iter().filter(|a| !a.divs.is_empty()) {
        let Some(g) = &a.group else { continue };
        let e = seen.entry(g.clone()).or_default();
        match army_side(w, a, sides) {
            Side::Attack => e.0 = true,
            Side::Screen => e.1 = true,
            Side::Interior => {}
        }
    }
    seen.into_iter()
        .filter(|(_, (at, sc))| *at && *sc)
        .map(|(g, _)| g)
        .collect()
}

/// Every army's home side; an army in a group takes its group's (the side most of the group's
/// border divisions stand on), so a group never mixes an attack with a cover. In a MIXED group
/// (`mixed_groups`) each army keeps its own side: the group is split, never its armies (a live war
/// bed: a group formed before the operation held the western cover and two attacking armies; by
/// the group's majority the attackers' divisions on the target's border were detached as strays,
/// and when the majority flipped the group's front took the cover off the other border).
pub fn army_sides(w: &World, sides: &BTreeMap<u32, Side>) -> BTreeMap<String, Side> {
    let mut out: BTreeMap<String, Side> = BTreeMap::new();
    let mut per_group: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mixed = mixed_groups(w, sides);
    for a in &w.armies {
        let by = army_side_divs(w, a, sides);
        if let Some(g) = a.group.as_ref().filter(|g| !mixed.contains(*g)) {
            let e = per_group.entry(g.clone()).or_default();
            e.0 += by.get(&Side::Attack).map_or(0, Vec::len);
            e.1 += by.get(&Side::Screen).map_or(0, Vec::len);
        }
        out.insert(a.name.clone(), army_side(w, a, sides));
    }
    for a in &w.armies {
        if let Some((at, sc)) = a.group.as_ref().and_then(|g| per_group.get(g)) {
            out.insert(
                a.name.clone(),
                match (at, sc) {
                    (0, 0) => Side::Interior,
                    (x, y) if x > y => Side::Attack,
                    _ => Side::Screen,
                },
            );
        }
    }
    out
}

/// Two sides one army or group may join: the same, or one of them interior.
pub fn sides_join(a: Side, b: Side) -> bool {
    a == b || a == Side::Interior || b == Side::Interior
}

/// `sides_join` for the command structure: while an attack is on or dated (`attack_on`), an
/// interior army (no division on a border) joins only the attack or another interior army, never
/// a cover: what stands behind the line is the attack's to take after the cover's hold need.
pub fn sides_fit(a: Side, b: Side, attack_on: bool) -> bool {
    a == b || (sides_join(a, b) && !(attack_on && (a == Side::Screen || b == Side::Screen)))
}

/// A group's side from the borders its armies really cover or attack (each army by its own
/// divisions; interior armies decide nothing): Some(side) when one side, Interior when none,
/// None when mixed (`mixed_groups` splits it).
pub fn group_real_side(w: &World, group: &str, sides: &BTreeMap<u32, Side>) -> Option<Side> {
    let s: BTreeSet<Side> = w
        .armies
        .iter()
        .filter(|a| a.group.as_deref() == Some(group) && !a.divs.is_empty())
        .map(|a| army_side(w, a, sides))
        .filter(|s| *s != Side::Interior)
        .collect();
    match s.len() {
        0 => Some(Side::Interior),
        1 => s.into_iter().next(),
        _ => None,
    }
}

/// `structure` with each army's hold need (`hold_needs`): an army smaller than the need of its
/// piece of the border is a remnant.
pub fn structure_with(
    w: &World,
    task_armies: &BTreeSet<String>,
    busy: &BTreeSet<String>,
    hold: &BTreeMap<String, usize>,
) -> StructPlan {
    structure_sided(w, task_armies, busy, hold, &BTreeMap::new())
}

/// `structure_with` by border and role (`state_sides`): AN OPERATION NEVER UNCOVERS ANOTHER BORDER.
/// First, the divisions of an army that stand on the other side from its home (a cover in an
/// attacking army, an attacker in a cover) leave it: into an army of their side with room outside
/// any group of the other side, else into a new army (no `into`). Then merges, transfers and
/// groups only join armies of one side (or interior ones), so an army or a group the operation's
/// front takes holds no cover of another border. With no sides every army is interior (as before).
pub fn structure_sided(
    w: &World,
    task_armies: &BTreeSet<String>,
    busy: &BTreeSet<String>,
    hold: &BTreeMap<String, usize>,
    sides: &BTreeMap<u32, Side>,
) -> StructPlan {
    let mut plan = StructPlan {
        potential_before: potential(w, task_armies),
        ..Default::default()
    };
    let line: Vec<usize> = (0..w.armies.len())
        .filter(|i| !task_armies.contains(&w.armies[*i].name) && !w.armies[*i].divs.is_empty())
        .collect();
    for a in task_armies {
        plan.kept.push((a.clone(), "task army".into()));
    }
    let divs: usize = line.iter().map(|i| w.armies[*i].divs.len()).sum();
    let limit = line
        .iter()
        .map(|i| w.armies[*i].limit as usize)
        .max()
        .unwrap_or(24)
        .max(1);
    plan.needed_armies = divs.div_ceil(limit);
    // sizes as orders apply (so two orders never fill the same room twice)
    let mut size: HashMap<String, usize> = w
        .armies
        .iter()
        .map(|a| (a.name.clone(), a.divs.len()))
        .collect();
    let room = |size: &HashMap<String, usize>, i: usize| {
        (w.armies[i].limit as usize).saturating_sub(size[&w.armies[i].name])
    };
    let shares_state = |a: usize, b: usize| {
        w.armies[a]
            .states
            .keys()
            .any(|s| w.armies[b].states.contains_key(s))
    };
    let home = army_sides(w, sides);
    // AN ARMY WITHOUT A SIDE DECIDES NOTHING (a lost war bed: a 2-division interior army paired
    // with the western cover army, every later army joined that cover group as "interior", and its
    // cover front claimed 97 divisions while the Polish attack got 0-1): while an attack is on or
    // dated, an interior army goes with the attack, never into the cover
    let attack_on = sides.values().any(|s| *s == Side::Attack);
    // (nor does it take its group's side then: it stands behind the line whatever group it is in)
    let behind: Vec<bool> = w
        .armies
        .iter()
        .map(|a| attack_on && army_side(w, a, sides) == Side::Interior)
        .collect();
    let side_of = |i: usize| {
        if behind[i] {
            Side::Interior
        } else {
            home.get(&w.armies[i].name)
                .copied()
                .unwrap_or(Side::Interior)
        }
    };
    let joins = |i: usize, j: usize| sides_fit(side_of(i), side_of(j), attack_on);
    let mut splitting: BTreeSet<String> = BTreeSet::new();
    // 00. A MIXED GROUP IS SPLIT ONCE, by whole armies (a group front takes every army of the
    // group): the side with fewer divisions leaves, into a group of its side with room, else
    // together into a new group, else (one army) with an ungrouped army of its side; when that
    // side cannot form a group, the other side leaves instead; neither: kept with a row
    let mixed = mixed_groups(w, sides);
    let mut room_left: BTreeMap<String, usize> = w
        .groups
        .iter()
        .map(|g| {
            (
                g.name.clone(),
                (g.limit.max(1) as usize).saturating_sub(
                    w.armies
                        .iter()
                        .filter(|a| {
                            a.group.as_deref() == Some(g.name.as_str()) && !a.divs.is_empty()
                        })
                        .count(),
                ),
            )
        })
        .collect();
    let pure_side = |g: &str| -> Option<Side> {
        if mixed.contains(g) {
            return None;
        }
        let s: BTreeSet<Side> = line
            .iter()
            .filter(|i| w.armies[**i].group.as_deref() == Some(g))
            .map(|i| side_of(*i))
            .filter(|s| *s != Side::Interior)
            .collect();
        (s.len() == 1).then(|| *s.iter().next().unwrap())
    };
    for g in &mixed {
        let members: Vec<usize> = line
            .iter()
            .copied()
            .filter(|i| w.armies[*i].group.as_deref() == Some(g.as_str()))
            .collect();
        if members.iter().any(|i| busy.contains(&w.armies[*i].name)) {
            plan.kept.push((
                g.clone(),
                "a mixed group with an army in a running offensive: split once it ends".into(),
            ));
            continue;
        }
        let of = |s: Side| -> Vec<usize> {
            members
                .iter()
                .copied()
                .filter(|i| side_of(*i) == s)
                .collect()
        };
        let divs_of = |v: &[usize]| -> usize { v.iter().map(|i| w.armies[*i].divs.len()).sum() };
        let (at, sc) = (of(Side::Attack), of(Side::Screen));
        let order = if divs_of(&at) < divs_of(&sc) {
            [(Side::Attack, at.clone()), (Side::Screen, sc.clone())]
        } else {
            [(Side::Screen, sc.clone()), (Side::Attack, at.clone())]
        };
        let mut done = false;
        for (side, leavers) in order {
            let names: Vec<String> = leavers.iter().map(|i| w.armies[*i].name.clone()).collect();
            // (a side whose armies are all kept out of the structure has nothing to move)
            if names.is_empty() {
                continue;
            }
            let why = |how: &str| {
                format!("{g} holds attacking and covering armies (a group front takes every army): {} ({:?}) leave{how}", names.join(", "), side)
            };
            // a group of their side with room for all of them
            let into = room_left
                .iter()
                .filter(|(o, r)| *o != g && **r >= names.len() && pure_side(o) == Some(side))
                .map(|(o, _)| o.clone())
                .next();
            if let Some(o) = into {
                *room_left.get_mut(&o).unwrap() -= names.len();
                plan.orders.push((
                    StructOrder::Join {
                        armies: names.clone(),
                        group: o.clone(),
                    },
                    why(&format!(" into {o}, a group of their side")),
                ));
            } else if names.len() >= 2 {
                plan.orders.push((
                    StructOrder::Group {
                        armies: names.clone(),
                    },
                    why(" together as a new group"),
                ));
            } else if let Some(p) = line.iter().copied().find(|j| {
                w.armies[*j].group.is_none()
                    && side_of(*j) == side
                    && !busy.contains(&w.armies[*j].name)
            }) {
                splitting.insert(w.armies[p].name.clone());
                plan.orders.push((
                    StructOrder::Group {
                        armies: vec![names[0].clone(), w.armies[p].name.clone()],
                    },
                    why(&format!(" with {} as a new group", w.armies[p].name)),
                ));
            } else {
                continue;
            }
            splitting.extend(members.iter().map(|i| w.armies[*i].name.clone()));
            done = true;
            break;
        }
        if !done {
            plan.kept.push((
                g.clone(),
                "a mixed group neither side of which can form a group of its own".into(),
            ));
        }
    }
    // 0. divisions on the other side from their army's home leave it first (detached to their
    // side before anything joins): the cover of another border stays on it
    for &i in &line {
        let a = &w.armies[i];
        let h = side_of(i);
        if h == Side::Interior || busy.contains(&a.name) {
            continue;
        }
        let other = if h == Side::Attack {
            Side::Screen
        } else {
            Side::Attack
        };
        let by = army_side_divs(w, a, sides);
        let Some(away) = by
            .get(&other)
            .filter(|v| !v.is_empty() && v.len() < size[&a.name])
        else {
            continue;
        };
        let n = away.len();
        let target = line
            .iter()
            .copied()
            .filter(|j| {
                *j != i
                    && side_of(*j) == other
                    && !busy.contains(&w.armies[*j].name)
                    && room(&size, *j) >= n
            })
            .max_by_key(|j| (shares_state(i, *j), room(&size, *j)));
        let into = target.map(|j| w.armies[j].name.clone()).unwrap_or_default();
        let ids: Vec<String> = away.iter().map(|d| w.divs[*d].id.clone()).collect();
        *size.get_mut(&a.name).unwrap() -= n;
        if let Some(j) = target {
            *size.get_mut(&w.armies[j].name).unwrap() += n;
            splitting.insert(w.armies[j].name.clone());
        }
        splitting.insert(a.name.clone());
        let whose = if other == Side::Screen {
            "the cover of another border"
        } else {
            "on the operation's border"
        };
        for chunk in ids.chunks(18) {
            plan.orders.push((
                StructOrder::Detach {
                    from: a.name.clone(),
                    into: into.clone(),
                    divisions: chunk.to_vec(),
                },
                format!(
                    "{} of {} stand {whose}, away from its side: they leave it for {} first",
                    n,
                    a.name,
                    if into.is_empty() {
                        "a new army"
                    } else {
                        into.as_str()
                    }
                ),
            ));
        }
    }
    let busy: BTreeSet<String> = busy
        .iter()
        .cloned()
        .chain(splitting.iter().cloned())
        .collect();
    let busy = &busy;
    // 1. over-limit armies give their excess to a neighbour with room (never a new army)
    for &i in &line {
        let a = &w.armies[i];
        let over = size[&a.name].saturating_sub(a.limit as usize);
        if over == 0 || busy.contains(&a.name) {
            continue;
        }
        let target = line
            .iter()
            .copied()
            .filter(|j| {
                *j != i
                    && joins(i, *j)
                    && !busy.contains(&w.armies[*j].name)
                    && room(&size, *j) >= over
            })
            .max_by_key(|j| {
                (
                    shares_state(i, *j),
                    w.armies[*j].group == a.group,
                    room(&size, *j),
                )
            });
        if let Some(j) = target {
            let ids: Vec<String> = a
                .divs
                .iter()
                .rev()
                .take(over)
                .map(|d| w.divs[*d].id.clone())
                .collect();
            *size.get_mut(&a.name).unwrap() -= over;
            *size.get_mut(&w.armies[j].name).unwrap() += over;
            plan.orders.push((
                StructOrder::Detach {
                    from: a.name.clone(),
                    into: w.armies[j].name.clone(),
                    divisions: ids,
                },
                format!(
                    "{} holds {} over its general's limit of {}",
                    a.name, over, a.limit
                ),
            ));
        }
    }
    // 2. while more line armies than needed: the smallest goes into a neighbour with room
    let mut alive: Vec<usize> = line.clone();
    loop {
        if alive.len() <= plan.needed_armies {
            break;
        }
        let mut by_size: Vec<usize> = alive
            .iter()
            .copied()
            .filter(|i| !busy.contains(&w.armies[*i].name))
            .collect();
        by_size.sort_by_key(|i| size[&w.armies[*i].name]);
        let mut done = false;
        for &i in &by_size {
            let n = size[&w.armies[i].name];
            let target = alive
                .iter()
                .copied()
                .filter(|j| {
                    *j != i
                        && joins(i, *j)
                        && !busy.contains(&w.armies[*j].name)
                        && room(&size, *j) >= n
                })
                .max_by_key(|j| {
                    (
                        shares_state(i, *j),
                        w.armies[*j].group == w.armies[i].group,
                        size[&w.armies[*j].name],
                    )
                });
            if let Some(j) = target {
                let (from, into) = (w.armies[i].name.clone(), w.armies[j].name.clone());
                *size.get_mut(&into).unwrap() += n;
                size.insert(from.clone(), 0);
                plan.orders.push((
                    StructOrder::Merge {
                        from: from.clone(),
                        into: into.clone(),
                    },
                    format!(
                        "{} line armies for {} divisions at a limit of {}: {from} ({n}) joins {into}",
                        alive.len(),
                        divs,
                        limit
                    ),
                ));
                alive.retain(|x| *x != i);
                done = true;
                break;
            }
        }
        if !done {
            break;
        }
    }
    // 2b. a remnant (too small to hold its piece of the border at the enemy's force there, see
    // hold_needs) goes into a neighbour with room even when the army count is not over the need
    for i in alive.clone() {
        let n = size[&w.armies[i].name];
        let Some(&remnant) = hold.get(&w.armies[i].name) else {
            continue;
        };
        if n == 0 || n >= remnant || busy.contains(&w.armies[i].name) {
            continue;
        }
        let target = alive
            .iter()
            .copied()
            .filter(|j| {
                *j != i
                    && joins(i, *j)
                    && !busy.contains(&w.armies[*j].name)
                    && size[&w.armies[*j].name] >= n
                    && room(&size, *j) >= n
            })
            .max_by_key(|j| {
                (
                    shares_state(i, *j),
                    w.armies[*j].group == w.armies[i].group,
                    room(&size, *j),
                )
            });
        if let Some(j) = target {
            let (from, into) = (w.armies[i].name.clone(), w.armies[j].name.clone());
            *size.get_mut(&into).unwrap() += n;
            size.insert(from.clone(), 0);
            plan.orders.push((
                StructOrder::Merge { from: from.clone(), into: into.clone() },
                format!("{from} is a remnant of {n} divisions (its piece of the border needs {remnant} at the enemy's force): it joins {into}"),
            ));
            alive.retain(|x| *x != i);
        } else {
            // no neighbour has room (every other army at its limit): the remnant is filled to the
            // even share from the fullest armies instead, so no army stands with no weight
            // the share every army can have at once (the floor: with the ceiling, 122 divisions in
            // 6 armies made a share of 21 that one army always missed; a live bed sent 173
            // detaches in 83 game days, one army filled from another and back): once every army
            // stands at it, no order goes, the structure stands
            let even = divs / alive.len().max(1);
            if n >= even {
                continue;
            }
            let mut need = even.saturating_sub(n);
            let mut donors: Vec<usize> = alive
                .iter()
                .copied()
                .filter(|j| *j != i && joins(i, *j) && !busy.contains(&w.armies[*j].name))
                .collect();
            donors.sort_by_key(|j| {
                (
                    std::cmp::Reverse(size[&w.armies[*j].name]),
                    !shares_state(i, *j),
                )
            });
            for j in donors {
                if need == 0 {
                    break;
                }
                let give = size[&w.armies[j].name].saturating_sub(even).min(need);
                if give == 0 {
                    continue;
                }
                let ids: Vec<String> = w.armies[j]
                    .divs
                    .iter()
                    .rev()
                    .take(give)
                    .map(|d| w.divs[*d].id.clone())
                    .collect();
                *size.get_mut(&w.armies[j].name).unwrap() -= give;
                *size.get_mut(&w.armies[i].name).unwrap() += give;
                need -= give;
                plan.orders.push((
                    StructOrder::Detach { from: w.armies[j].name.clone(), into: w.armies[i].name.clone(), divisions: ids },
                    format!("{} is a remnant of {n} divisions and no army has room: {give} come from {} (even share {even})",
                        w.armies[i].name, w.armies[j].name),
                ));
            }
        }
    }
    // 3. ungrouped line armies: into new groups filled to the marshal limit (any number of them)
    let glimit = w
        .groups
        .iter()
        .map(|g| g.limit as usize)
        .max()
        .unwrap_or(5)
        .max(2);
    let mut ungrouped: Vec<String> = alive
        .iter()
        .filter(|i| w.armies[**i].group.is_none() && !splitting.contains(&w.armies[**i].name))
        .map(|i| w.armies[*i].name.clone())
        .collect();
    // A WRONGLY FORMED GROUP IS REGROUPED, NEVER GROWN: while an attack is on or dated, the
    // interior armies of a cover group (no division on a border) leave it for the attack once its
    // covering armies stand at their hold need (unknown need: they stay, said)
    let mut strays: BTreeSet<String> = BTreeSet::new();
    if attack_on {
        for g in w.groups.iter().filter(|g| {
            !mixed.contains(&g.name) && group_real_side(w, &g.name, sides) == Some(Side::Screen)
        }) {
            let members: Vec<usize> = alive
                .iter()
                .copied()
                .filter(|i| w.armies[*i].group.as_deref() == Some(g.name.as_str()))
                .collect();
            let inner: Vec<usize> = members
                .iter()
                .copied()
                .filter(|i| {
                    army_side(w, &w.armies[*i], sides) == Side::Interior
                        && !busy.contains(&w.armies[*i].name)
                        && !splitting.contains(&w.armies[*i].name)
                })
                .collect();
            if inner.is_empty() {
                continue;
            }
            let covers: Vec<usize> = members
                .iter()
                .copied()
                .filter(|i| !inner.contains(i))
                .collect();
            let need: Option<usize> = covers
                .iter()
                .map(|i| hold.get(&w.armies[*i].name).copied())
                .sum();
            let have: usize = covers.iter().map(|i| size[&w.armies[*i].name]).sum();
            let names: Vec<String> = inner.iter().map(|i| w.armies[*i].name.clone()).collect();
            match need {
                Some(n) if have >= n => {
                    strays.extend(names.iter().cloned());
                    ungrouped.extend(names);
                }
                _ => plan.kept.push((
                    g.name.clone(),
                    format!(
                        "cover group: {} stay (its covering armies hold {have} of a hold need {})",
                        names.join(", "),
                        need.map_or("UNKNOWN".to_string(), |n| n.to_string())
                    ),
                )),
            }
        }
    }
    let all_line = alive.len();
    plan.needed_groups = all_line.div_ceil(glimit);
    // first into the existing groups with room under their marshal's limit (the armies there
    // share their front), then new groups in even shares (6 armies at a limit of 5: 3 and 3,
    // never 5 and one left alone)
    let mut rest: Vec<String> = Vec::new();
    // (the room left after the mixed groups' leavers joined)
    let mut room: Vec<(String, usize)> = w
        .groups
        .iter()
        .map(|g| (g.name.clone(), room_left.get(&g.name).copied().unwrap_or(0)))
        .collect();
    let mut group_joins: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // (a group's side is its armies' real borders, never the first army's; a stray is interior)
    let group_side = |g: &str| group_real_side(w, g, sides).unwrap_or(Side::Interior);
    let own = |a: &str| {
        if strays.contains(a) {
            Side::Interior
        } else {
            side_of(w.army_index[a])
        }
    };
    for a in &ungrouped {
        // the group whose armies stand nearest (a shared state), else the one with most room;
        // only a group of the army's side
        let ai = w.army_index[a];
        let best = room
            .iter_mut()
            // (never into a mixed group, which is being split: by its armies' own sides)
            .filter(|(g, r)| {
                *r > 0
                    && !mixed.contains(g)
                    && Some(g.as_str()) != w.armies[ai].group.as_deref()
                    && sides_fit(own(a), group_side(g), attack_on)
            })
            .max_by_key(|(g, r)| {
                let near = w.armies.iter().any(|b| {
                    b.group.as_deref() == Some(g.as_str())
                        && b.states.keys().any(|s| w.armies[ai].states.contains_key(s))
                });
                (near, *r)
            });
        match best {
            Some((g, r)) => {
                *r -= 1;
                group_joins.entry(g.clone()).or_default().push(a.clone());
            }
            _ => rest.push(a.clone()),
        }
    }
    for (group, armies) in group_joins {
        plan.orders.push((
            StructOrder::Join { armies: armies.clone(), group: group.clone() },
            if armies.iter().any(|a| strays.contains(a)) {
                format!("{} stand behind the line in a cover group while an attack is on or dated: they join {group} (room under its limit)", armies.join(", "))
            } else {
                format!("{} without a field marshal joins {group} (room under its limit)", armies.join(", "))
            },
        ));
    }
    // new groups one side at a time (interior armies go with the attack, else the screen)
    let mut by_side: BTreeMap<Side, Vec<String>> = BTreeMap::new();
    for a in rest {
        by_side.entry(own(&a)).or_default().push(a);
    }
    if let Some(inner) = by_side.remove(&Side::Interior) {
        // (never into the cover while an attack is on or dated: then they form their own group)
        let to = if by_side.contains_key(&Side::Attack) {
            Side::Attack
        } else if attack_on {
            Side::Interior
        } else {
            Side::Screen
        };
        by_side.entry(to).or_default().extend(inner);
    }
    for rest in by_side.into_values() {
        if rest.len() >= 2 {
            let n = rest.len().div_ceil(glimit);
            let size = rest.len().div_ceil(n);
            for chunk in rest.chunks(size) {
                plan.orders.push((
                    StructOrder::Group {
                        armies: chunk.to_vec(),
                    },
                    format!("{} armies without a field marshal", chunk.len()),
                ));
            }
        } else {
            for a in rest {
                if strays.contains(&a) {
                    plan.kept.push((a, "behind the line in a cover group: no group of the attack has room and no army to group with".into()));
                    continue;
                }
                // every group full and one army left over (6 armies at a limit of 5): it forms a new
                // group with the grouped army nearest to it (a shared state, else the smallest), so
                // no army stands outside a group (a live 1939 declaration bed: 5 + 1 alone at the end)
                let ai = w.army_index[&a];
                let donor = alive
                    .iter()
                    .map(|i| &w.armies[*i])
                    .filter(|b| {
                        b.name != a
                            && b.group.is_some()
                            && !busy.contains(&b.name)
                            && !b.divs.is_empty()
                            && sides_fit(
                                own(&a),
                                home.get(&b.name).copied().unwrap_or(Side::Interior),
                                attack_on,
                            )
                    })
                    .max_by_key(|b| {
                        (
                            b.states.keys().any(|s| w.armies[ai].states.contains_key(s)),
                            std::cmp::Reverse(b.divs.len()),
                        )
                    });
                match donor {
                Some(b) => plan.orders.push((
                    StructOrder::Group { armies: vec![a.clone(), b.name.clone()] },
                    format!("{a} is alone and every group is full: it forms a new group with {} (from {})", b.name, b.group.as_deref().unwrap_or("")),
                )),
                None => plan.kept.push((a, "alone without a group and no grouped army to pair with".into())),
            }
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::front::FrontModel;
    use crate::exec_units::synth;
    use crate::exec_units::world::{Army, PlanOrder, TemplateBook};

    /// A group whose front order (id 10) carries divisions directly and through its offensive (id 11).
    pub(crate) fn with_group_front(
        w: &mut World,
        root: &[&str],
        offensive: &[&str],
        states: &[u32],
    ) {
        use crate::exec_units::world::{Group, PlanOrder};
        let ids = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        w.groups.push(Group {
            name: "G".into(),
            orders: vec![PlanOrder {
                id: 10,
                kind: "front".into(),
                states: states.to_vec(),
                division_ids: ids(root),
                children: vec![PlanOrder {
                    id: 11,
                    kind: "offensive".into(),
                    division_ids: ids(offensive),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
    }

    /// The task map reads the group fronts' division lists (the offensive's order first), and a
    /// division moved off the front (on no order now) keeps its task while the order stands.
    #[test]
    fn the_task_map_reads_the_group_fronts_and_keeps_a_division_moved_off_it() {
        let mut w = synth::two_borders(
            &[(1, 6), (2, 4)],
            &[(11, "E", Some(2.0))],
            &[(1, 11), (1, 2)],
        );
        with_group_front(&mut w, &["d1-0", "d1-1", "ghost"], &["d1-1", "d1-2"], &[1]);
        let f = front_tasks(&w, &BTreeMap::new());
        assert_eq!(f.get("d1-0"), Some(&("G".to_string(), 10)));
        assert_eq!(f.get("d1-1"), Some(&("G".to_string(), 11)));
        assert!(!f.contains_key("ghost") && f.len() == 3, "{f:?}");
        // d2-0 was on the front last hour and was moved for a defence answer: on no order now
        let mut kept = f.clone();
        kept.insert("d2-0".into(), ("G".into(), 10));
        kept.insert("d2-1".into(), ("G".into(), 99));
        let i = w.div_index["d2-0"];
        w.divs[i].plan_order = Some(0);
        let f2 = front_tasks(&w, &kept);
        assert_eq!(
            f2.get("d2-0"),
            Some(&("G".to_string(), 10)),
            "kept while its order stands"
        );
        assert!(
            !f2.contains_key("d2-1"),
            "an order that is gone releases the division"
        );
        // on another order now: it is that order's, not the front's
        w.divs[i].plan_order = Some(55);
        assert!(!front_tasks(&w, &kept).contains_key("d2-0"));
    }

    /// Cut from a campaign game (1853 of 1853 allocation rows free 0, attack 0): the operation's
    /// own border was held at its full need from the free force while the group front's divisions
    /// standing on it were not counted. A front division carries its task, is never free, and
    /// counts toward the hold of the segment it stands on; the free force is what is left.
    #[test]
    fn front_divisions_are_not_free_and_hold_the_line_they_stand_on() {
        let w = synth::two_borders(
            &[(1, 6), (2, 6)],
            &[(11, "E", Some(3.0))],
            &[(1, 11), (1, 2)],
        );
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let plain = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            1,
        );
        let mut w2 = w.clone();
        with_group_front(
            &mut w2,
            &["d1-0", "d1-1", "d1-2", "d1-3", "d1-4", "d1-5"],
            &[],
            &[1],
        );
        let ap = AllocParams {
            front: front_tasks(&w2, &BTreeMap::new()),
            ..AllocParams::default()
        };
        let a = allocate(&w2, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 1);
        assert_eq!(a.free, 6);
        assert_eq!(a.front.len(), 6);
        for k in 0..6 {
            assert_eq!(
                a.task.get(&format!("d1-{k}")),
                Some(&Task::Front("G".into(), 10))
            );
        }
        let key = &m.segments.iter().find(|s| s.own_state == 1).unwrap().key;
        assert_eq!(a.covered.get(key), Some(&6));
        let need = m.segments[m.by_key[key]].need;
        assert_eq!(
            a.quota.get(key).map_or(0, |q| q.0),
            need.saturating_sub(6),
            "the free force holds only what the front does not"
        );
        assert!(a.hold_shortfall <= plain.hold_shortfall);
        // every free division has a task of the allocation's own
        assert!((0..6).all(|k| a
            .task
            .get(&format!("d2-{k}"))
            .is_some_and(|t| !matches!(t, Task::Front(..) | Task::Op(..)))));
        assert_eq!(a.json()["free"], 6);
    }

    /// Cut from a war bed (no_attack_funded every hour the cover front stood: front 76-77 of 98
    /// divisions, attack 12-13, while the covered border's hold need was 13): a cover group's front
    /// keeps only its borders' hold need from the assessment; every division above it is free for
    /// the attack; an unread enemy on a covered border is UNKNOWN and frees nothing.
    #[test]
    fn a_cover_front_claims_only_its_borders_hold_need() {
        // state 1 faces F (the cover, 20 of ours in group G's front), state 2 faces E (the operation)
        let mut w = synth::two_borders(
            &[(1, 20), (2, 6)],
            &[(11, "E", Some(3.0)), (12, "F", Some(2.0))],
            &[(1, 12), (2, 11), (1, 2)],
        );
        let cover: Vec<String> = (0..20).map(|k| format!("d1-{k}")).collect();
        with_group_front(
            &mut w,
            &cover.iter().map(String::as_str).collect::<Vec<_>>(),
            &[],
            &[1],
        );
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let base = AllocParams {
            front: front_tasks(&w, &BTreeMap::new()),
            focus: ["E".to_string()].into_iter().collect(),
            ..AllocParams::default()
        };
        let ap = AllocParams {
            cover_groups: ["G".to_string()].into_iter().collect(),
            ..base.clone()
        };
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 1);
        let need: usize = m
            .segments
            .iter()
            .filter(|s| s.own_state == 1)
            .map(|s| border_hold_need(&w, s, &fp, &gr, &ap, true).0)
            .sum();
        // THE CAP NEVER SWITCHES OFF WITH THE GROUP OBJECT (the lost war's replay: 33 of 366 runs
        // before the declaration had no cover group by the hour's sides and the front kept all):
        // the same front without the structure naming G a cover is capped the same, and says why
        let by_front = allocate(&w, &m, &fp, &gr, &base, &BTreeMap::new(), None, 1);
        assert_eq!(
            (by_front.front.len(), by_front.free),
            (need, 6 + 20 - need),
            "a front facing no target border keeps its hold need: {:?}",
            by_front.cover_claim
        );
        let row = by_front
            .decisions
            .iter()
            .find(|d| d["kind"] == "cover_claim")
            .expect("a cover_claim row without a cover group");
        assert_eq!(
            row["cover_by"], "group front facing no target border",
            "{row}"
        );
        // a group front that faces the target's border is the attack's line: never capped here
        let mut wt = w.clone();
        wt.groups.clear();
        with_group_front(
            &mut wt,
            &cover.iter().map(String::as_str).collect::<Vec<_>>(),
            &[],
            &[1, 2],
        );
        let mt = FrontModel::build(&wt, &TemplateBook::default(), &fp, &gr);
        let bt = AllocParams {
            front: front_tasks(&wt, &BTreeMap::new()),
            ..base.clone()
        };
        let t = allocate(&wt, &mt, &fp, &gr, &bt, &BTreeMap::new(), None, 1);
        assert_eq!(
            t.front.len(),
            20,
            "a front on the target's border keeps its divisions: {:?}",
            t.cover_claim
        );
        assert!(
            need > 0 && need < 20,
            "the test needs a need below the claim: {need}"
        );
        assert_eq!(
            a.front.len(),
            need,
            "the cover front keeps exactly its need, no margin: {:?}",
            a.cover_claim
        );
        assert_eq!(
            a.free,
            6 + 20 - need,
            "every division above the need is free"
        );
        assert_eq!(a.cover_claim["G"], (20, Some(need), need, 20 - need));
        assert_eq!(
            a.front_in, ap.front,
            "the re-run test reads the given map, not the trimmed one"
        );
        let row = a
            .decisions
            .iter()
            .find(|d| d["kind"] == "cover_claim")
            .expect("a cover_claim row");
        assert!(
            row["inputs"][0]["enemy_seen"].is_number()
                && row["inputs"][0]["need"].is_number()
                && row["freed"] == json!(20 - need),
            "{row}"
        );
        // the kept stand on the covered border; the freed get the allocation's own tasks
        assert!(a.front.keys().all(|d| d.starts_with("d1-")));
        assert!(cover
            .iter()
            .filter(|d| !a.front.contains_key(*d))
            .all(|d| a.task.get(d).is_none_or(|t| !matches!(t, Task::Front(..)))));
        // same input, same answer (stable across hours)
        let again = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), Some(&a), 2);
        assert_eq!(
            again.front.keys().collect::<Vec<_>>(),
            a.front.keys().collect::<Vec<_>>()
        );
        // the enemy across the cover is unread: UNKNOWN, nothing freed, said
        let mut blind = m.clone();
        for s in blind.segments.iter_mut().filter(|s| s.own_state == 1) {
            s.enemy = None;
            s.enemy_seen = None;
        }
        let u = allocate(&w, &blind, &fp, &gr, &ap, &BTreeMap::new(), None, 1);
        assert_eq!(
            (u.front.len(), u.free),
            (20, 6),
            "an unknown need frees nothing"
        );
        let row = u
            .decisions
            .iter()
            .find(|d| d["kind"] == "cover_claim")
            .expect("the UNKNOWN is a row");
        assert_eq!(row["need"], "UNKNOWN", "{row}");
        assert!(
            row["unknown"]["enemy_unread"]
                .as_array()
                .is_some_and(|v| !v.is_empty()),
            "{row}"
        );
    }

    /// Pitfall of the side structure: a cover army that stays ungrouped (alone) on the border of a
    /// war due has no group front to cap and no group-front writer; it still gets its hold from
    /// the allocation.
    #[test]
    fn a_lone_ungrouped_cover_army_still_gets_its_hold() {
        let w = synth::two_borders(
            &[(1, 8), (2, 6)],
            &[(11, "E", Some(3.0)), (12, "NF", Some(2.0))],
            &[(1, 12), (2, 11), (1, 2)],
        );
        assert!(w.groups.is_empty());
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let ap = AllocParams {
            focus: ["E".to_string()].into_iter().collect(),
            war_due: ["NF".to_string()].into_iter().collect(),
            cover_groups: ["G".to_string()].into_iter().collect(),
            ..AllocParams::default()
        };
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 1);
        assert!(a.cover_claim.is_empty() && a.front.is_empty());
        for s in m.segments.iter().filter(|s| s.own_state == 1) {
            let need = border_hold_need(&w, s, &fp, &gr, &ap, true).0;
            let held = a
                .task
                .values()
                .filter(|t| matches!(t, Task::Hold(k) if *k == s.key))
                .count();
            assert!(
                need > 0 && held >= need.min(s.own.len()),
                "{}: holds {held} of {need}: quota {:?} tasks {:?} shortfall {}",
                s.key,
                a.quota,
                a.task,
                a.hold_shortfall
            );
        }
    }

    /// The cover cap never under-holds a covered border (a war bed's France: war need 13, the
    /// war-due step kept 13 of those standing, the cap kept 2 for the neutrals, the quotas made 13
    /// held): on every border the cover front's states face, the hold quota and the front divisions
    /// counted there reach the border's hold need; a division in a state facing two war-due
    /// borders is kept for one of them only, and the cover front's divisions and the hold tasks
    /// together reach the summed need.
    #[test]
    fn a_covered_border_never_stands_below_its_hold_need() {
        // state 1 faces F and F2 (both due) and the neutral N; state 2 faces the operation's E
        let mut w = synth::two_borders(
            &[(1, 20), (2, 6)],
            &[
                (11, "E", Some(3.0)),
                (12, "F", Some(6.0)),
                (13, "F2", Some(4.0)),
                (14, "N", Some(2.0)),
            ],
            &[(2, 11), (1, 12), (1, 13), (1, 14)],
        );
        let cover: Vec<String> = (0..20).map(|k| format!("d1-{k}")).collect();
        with_group_front(
            &mut w,
            &cover.iter().map(String::as_str).collect::<Vec<_>>(),
            &[],
            &[1],
        );
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        // half the cover is also claimed by a group plan (the war-due step releases those too)
        let claims: BTreeMap<String, (String, String)> = cover
            .iter()
            .take(10)
            .map(|d| (d.clone(), ("op".to_string(), "group".to_string())))
            .collect();
        let ap = AllocParams {
            front: front_tasks(&w, &BTreeMap::new()),
            focus: ["E".to_string()].into_iter().collect(),
            war_due: ["F".to_string(), "F2".to_string()].into_iter().collect(),
            cover_groups: ["G".to_string()].into_iter().collect(),
            neutral_share: 1.0,
            ..AllocParams::default()
        };
        for cl in [BTreeMap::new(), claims] {
            let a = allocate(&w, &m, &fp, &gr, &ap, &cl, None, 1);
            let segs: Vec<&crate::exec_units::front::Segment> =
                m.segments.iter().filter(|s| s.own_state == 1).collect();
            assert!(
                segs.len() >= 3,
                "{:?}",
                m.segments.iter().map(|s| &s.key).collect::<Vec<_>>()
            );
            let mut total_need = 0;
            for s in &segs {
                let need = border_hold_need(&w, s, &fp, &gr, &ap, true).0;
                total_need += need;
                let held = a.quota.get(&s.key).map_or(0, |q| q.0)
                    + a.covered.get(&s.key).copied().unwrap_or(0);
                assert!(
                    held >= need,
                    "{}: held {held} of its need {need}: quota {:?} covered {:?} claim {:?}",
                    s.key,
                    a.quota,
                    a.covered,
                    a.cover_claim
                );
            }
            let keys: BTreeSet<&str> = segs.iter().map(|s| s.key.as_str()).collect();
            let holds = a
                .task
                .values()
                .filter(|t| matches!(t, Task::Hold(k) if keys.contains(k.as_str())))
                .count();
            assert!(
                holds + a.front.len() >= total_need,
                "holds {holds} + front {} below the summed need {total_need}",
                a.front.len()
            );
            // no division kept for two borders: the per-border kept counts sum to the divisions kept
            let row = a
                .decisions
                .iter()
                .find(|d| d["kind"] == "cover_claim")
                .expect("a cover_claim row");
            let kept_sum: u64 = row["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["kept_by_war_due_or_cut"].as_u64().unwrap())
                .sum();
            assert_eq!(kept_sum as usize, a.war_due_kept.len(), "{row}");
        }
    }

    /// FORCE AT THE DECLARATION (a war bed: the western cover front held 76 against a war need of
    /// 13, the Polish border stood at 20 of its war need of 42 on the declaration day, one state 0
    /// of 6, and the check read it "held by its operation"; two states were lost on the second
    /// day): every segment of the target's border, a war due, carries its war need as a hold the
    /// allocation fills before the attack; while the army cannot fill it the `war_due` row names
    /// the target's segments with need, standing and held, and `war_due_short` says it.
    #[test]
    fn the_targets_border_is_held_at_its_war_need_before_the_declaration() {
        let build = |n: usize| {
            let mut w = synth::two_borders(
                &[(1, n), (2, 0), (3, 1), (4, 2)],
                &[(11, "E", Some(3.0)), (12, "F", Some(6.0))],
                &[(2, 11), (3, 11), (4, 11), (1, 12)],
            );
            let cover: Vec<String> = (0..n).map(|k| format!("d1-{k}")).collect();
            with_group_front(
                &mut w,
                &cover.iter().map(String::as_str).collect::<Vec<_>>(),
                &[],
                &[1],
            );
            w
        };
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let model = |w: &World| {
            let mut m = FrontModel::build(w, &TemplateBook::default(), &fp, &gr);
            for s in m.segments.iter_mut() {
                s.relation = Relation::Peace;
                if s.tag == "E" {
                    s.need_if_war = 6;
                }
            }
            m
        };
        let base_of = |w: &World| AllocParams {
            front: front_tasks(w, &BTreeMap::new()),
            focus: ["E".to_string()].into_iter().collect(),
            war_due: ["E".to_string(), "F".to_string()].into_iter().collect(),
            ..AllocParams::default()
        };
        let row_of = |a: &Allocation| {
            a.war_due
                .iter()
                .find(|r| r["tag"] == "E")
                .cloned()
                .expect("the target's war_due row")
        };
        // an army too small for both borders: the target's border cannot be filled; it is said, per segment
        let small = build(8);
        let ms = model(&small);
        let short = allocate(
            &small,
            &ms,
            &fp,
            &gr,
            &base_of(&small),
            &BTreeMap::new(),
            None,
            1,
        );
        let r = row_of(&short);
        assert_eq!(r["target"], true, "{r}");
        assert!(r["short"].as_u64().unwrap() > 0, "{r}");
        assert_eq!(
            r["segments"].as_array().unwrap().len(),
            3,
            "one entry per segment: {r}"
        );
        assert!(
            r["segments"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s[2] == 0 && s[1] == 6),
            "the empty state is named with its need: {r}"
        );
        let f = short
            .faults
            .iter()
            .find(|f| f["fault"] == "war_due_short")
            .expect("war_due_short");
        assert!(
            f["borders"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["tag"] == "E"),
            "{f}"
        );
        // the cover front claims only its need, named a cover by the structure or by facing no
        // target border: the target's every segment is held at its war need
        let w = build(40);
        let m = model(&w);
        let base = base_of(&w);
        for ap in [
            AllocParams {
                cover_groups: ["G".to_string()].into_iter().collect(),
                ..base.clone()
            },
            base.clone(),
        ] {
            let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 1);
            for s in m.segments.iter().filter(|s| s.tag == "E") {
                let held = a.quota.get(&s.key).map_or(0, |q| q.0 + q.1)
                    + a.covered.get(&s.key).copied().unwrap_or(0);
                assert!(
                    held >= 6,
                    "{} held {held} of its war need 6: {:?}",
                    s.key,
                    a.quota.get(&s.key)
                );
            }
            assert_eq!(row_of(&a)["short"], 0, "{}", row_of(&a));
            assert!(
                !a.faults.iter().any(|f| f["fault"] == "war_due_short"),
                "{:?}",
                a.faults
            );
        }
    }

    /// Cut from a live war's screen rows: with the operation on one enemy, 42 divisions stood on
    /// borders that were no threat (a neutral asked 32; faction members and subjects screened).
    /// A friendly border keeps none, a neutral with no war planned its threat share, one a war
    /// is planned with its full screen.
    #[test]
    fn no_screen_against_friends_and_a_neutral_by_its_threat() {
        let w = synth::two_borders(
            &[(1, 10), (2, 10), (3, 10)],
            &[
                (11, "E", Some(4.0)),
                (12, "NF", Some(12.0)),
                (13, "NN", Some(12.0)),
            ],
            &[(1, 11), (2, 12), (3, 13)],
        );
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let keeps = |ap: &AllocParams, tag: &str| -> Option<u64> {
            let a = allocate(&w, &m, &fp, &gr, ap, &BTreeMap::new(), None, 10);
            a.screens
                .iter()
                .find(|x| x["tag"] == tag)
                .and_then(|x| x["keeps"].as_u64())
        };
        let mut ap = AllocParams {
            focus: ["E".to_string()].into_iter().collect(),
            neutral_share: 1.0,
            planned_war: ["NN".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let full = keeps(&ap, "NN").unwrap();
        assert!(full > 1, "{full}");
        assert!(
            keeps(&ap, "NF").unwrap() > 0,
            "an unknown neutral is screened"
        );
        ap.friendly = ["NF".to_string()].into_iter().collect();
        assert_eq!(keeps(&ap, "NF"), None, "a friend is never screened");
        ap.planned_war.clear();
        ap.neutral_share = 0.25;
        let part = keeps(&ap, "NN").unwrap();
        assert!(part >= 1 && part < full, "{part} of {full}");
        ap.neutral_share = 0.0;
        assert_eq!(keeps(&ap, "NN"), Some(0));
        let (friendly, goals) = diplomacy_sides(
            &json!({"player": {"tag": "ME"}, "faction": {"faction": {"members": [{"tag": "ME"}, {"tag": "F1"}]}},
            "subjects": [{"with": {"tag": "S1"}}], "guarantees_given": [{"with": {"tag": "G1"}}], "own_war_goals": [{"target": {"tag": "T1"}}]}),
        );
        assert_eq!(
            friendly,
            ["F1", "G1", "S1"].iter().map(|x| x.to_string()).collect()
        );
        assert_eq!(goals, ["T1".to_string()].into_iter().collect());
    }

    fn run(w: &World, prev: Option<&Allocation>) -> (FrontModel, Allocation) {
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(w, &TemplateBook::default(), &fp, &gr);
        let a = allocate(
            w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            prev,
            10,
        );
        (m, a)
    }

    /// Campaign game 6: the reserve swapped between two stretches every 1-3 days as the enemy
    /// read flipped. A new reserve place moves it only once it stayed the choice for the march.
    #[test]
    fn a_reserve_moves_only_once_its_new_place_stayed_weaker_for_the_march_there() {
        let mut w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let own: Vec<StateId> = m.segments.iter().map(|s| s.own_state).collect();
        for p in own.windows(2) {
            w.adj.entry(p[0]).or_default().insert(p[1]);
            w.adj.entry(p[1]).or_default().insert(p[0]);
        }
        let ap = AllocParams::default();
        let first = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        let chosen = first.reserve_at.clone().expect("a reserve place");
        let ci = m.by_key[&chosen];
        let oi = (0..m.segments.len()).find(|i| *i != ci).unwrap();
        let old = m.segments[oi].key.clone();
        let march = w
            .reserve_hours(m.segments[oi].own_state, m.segments[ci].own_state)
            .expect("a march read");
        assert!(march > 0.0);
        // the reserve stood at `old`, now far stronger than the chosen place: the new place waits
        m.segments[oi].defend.p = m.segments[ci].defend.p + 1.0;
        let mut prev = first.clone();
        prev.reserve_at = Some(old.clone());
        prev.reserve_move = None;
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), Some(&prev), 20);
        assert_eq!(
            a.reserve_at.as_deref(),
            Some(old.as_str()),
            "not moved on the first read"
        );
        assert_eq!(a.reserve_move, Some((chosen.clone(), 20)));
        // still the choice after the march time: it moves
        let later = 20 + march.ceil() as GameHour;
        let b = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), Some(&a), later);
        assert_eq!(b.reserve_at.as_deref(), Some(chosen.as_str()));
        assert_eq!(b.reserve_move, None);
    }

    /// A border of a war due (its declaration within the lead) is screened at its war need
    /// before the declaration, ahead of the peace screens.
    #[test]
    fn a_border_of_a_war_due_is_screened_at_its_war_need() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let tag = m.segments[0].tag.clone();
        for s in m.segments.iter_mut() {
            s.relation = Relation::Peace;
        }
        let ap = AllocParams {
            war_due: [tag.clone()].into_iter().collect(),
            ..Default::default()
        };
        assert!(m.segments.iter().any(|s| s.tag == tag && s.need_if_war > 0));
        let none = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            10,
        );
        assert!(
            none.quota.values().all(|q| q.0 == 0),
            "at peace with no war due: no screen ({:?})",
            none.quota
        );
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        for s in m.segments.iter().filter(|s| s.tag == tag) {
            assert!(
                a.quota.get(&s.key).map_or(0, |q| q.0) >= s.need_if_war,
                "{} holds {:?} of {}",
                s.key,
                a.quota.get(&s.key),
                s.need_if_war
            );
        }
    }

    /// The guarantor's border at war keeps the cover standing on it up to its war need (the bed:
    /// 10 kept before the declaration, 3 the day after against the 7 seen, short again when the
    /// 28 arrived); with nothing standing, the odds on what is seen as before (no pull of more).
    #[test]
    fn a_border_at_war_keeps_its_standing_cover_up_to_the_war_need() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let ap = AllocParams {
            focus: ["NOT-THIS-ONE".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let mut s = m.segments.remove(0);
        s.relation = Relation::War;
        s.battles.clear();
        s.enemy_seen = Some(1.0);
        s.need_if_war = 8;
        s.need = s.need.max(8);
        s.own.clear();
        let (seen_only, _) = border_hold_need(&w, &s, &fp, &gr, &ap, true);
        assert!(
            seen_only < 6,
            "the odds on one division seen ask few: {seen_only}"
        );
        s.own = (0..6).collect();
        let (k, why) = border_hold_need(&w, &s, &fp, &gr, &ap, true);
        assert_eq!(k, 6, "{why}");
        s.own = (0..12).collect();
        assert_eq!(
            border_hold_need(&w, &s, &fp, &gr, &ap, true).0,
            8,
            "never above the war need"
        );
        // at peace (no war due) the rule does not apply
        s.relation = Relation::Peace;
        assert!(border_hold_need(&w, &s, &fp, &gr, &ap, true).0 < 6);
    }

    /// A war bed (the gate's Poland war, 14 provinces lost): the exclave's 11 divisions, front
    /// divisions of the group attacking from the main border, left it in peace; the allocation then
    /// held it with 26 divisions of the western cover that walked toward it for the whole war (every
    /// way crosses the enemy's land). An exclave keeps the front divisions standing on it for its
    /// hold, is never held by a division that cannot reach it, and its hold quota is capped by what
    /// can, so the rest stays with the operation; the defence answer sends only what can reach it.
    /// AN EXCLAVE'S ARMY IS NEVER GROUPED: the army standing on a state reached only across the
    /// enemy is named apart, and the structure pass given it as kept names it in no order, with
    /// or without a field marshal on the groups with room.
    #[test]
    fn an_exclave_holder_is_never_joined_into_a_group_with_or_without_a_field_marshal() {
        for marshal in [true, false] {
            let mut w = synth::line(6, 120, 3.0);
            for o in 1..5u32 {
                w.adj.entry(o).or_default().insert(o + 1);
                w.adj.entry(o + 1).or_default().insert(o);
            }
            for g in w.groups.iter_mut() {
                g.limit = 9;
                if !marshal {
                    g.marshal = None;
                }
            }
            // the exclave's divisions in an army of their own, outside any group
            let on6: Vec<usize> = (0..w.divs.len())
                .filter(|i| w.divs[*i].state == Some(6))
                .collect();
            assert!(on6.len() >= 2);
            for a in w.armies.iter_mut() {
                a.divs.retain(|i| !on6.contains(i));
                a.states.remove(&6);
            }
            let ax = w.armies.len();
            w.armies.push(super::super::world::Army {
                name: "AX".into(),
                limit: 24,
                divs: on6.clone(),
                states: [(6, on6.len() as u32)].into(),
                ..Default::default()
            });
            w.army_index.insert("AX".into(), ax);
            for i in &on6 {
                w.divs[*i].army = Some("AX".into());
            }
            let apart = apart_armies(&w, &mut Hops::new(&w));
            assert_eq!(
                apart.keys().cloned().collect::<Vec<_>>(),
                vec!["AX".to_string()],
                "{apart:?}"
            );
            assert_eq!(apart["AX"], 6);
            let names = |p: &StructPlan| {
                p.orders.iter().any(|(o, _)| match o {
                    StructOrder::Merge { from, into } | StructOrder::Detach { from, into, .. } => {
                        from == "AX" || into == "AX"
                    }
                    StructOrder::Group { armies } | StructOrder::Join { armies, .. } => {
                        armies.iter().any(|a| a == "AX")
                    }
                })
            };
            let kept: BTreeSet<String> = apart.keys().cloned().collect();
            let sp = structure_with(&w, &kept, &BTreeSet::new(), &BTreeMap::new());
            assert!(!names(&sp), "marshal {marshal}: {:?}", sp.orders);
            let plain = structure_with(&w, &BTreeSet::new(), &BTreeSet::new(), &BTreeMap::new());
            assert!(names(&plain), "marshal {marshal}: without the keep the pass groups the exclave's army (the fault this keep answers)");
        }
    }

    #[test]
    fn an_exclave_keeps_what_stands_on_it_and_is_never_held_from_across_the_enemy() {
        let mut w = synth::line(6, 120, 3.0);
        // the mainland 1..5 joined by own land; state 6 touches the rest only across the enemy
        for o in 1..5u32 {
            w.adj.entry(o).or_default().insert(o + 1);
            w.adj.entry(o + 1).or_default().insert(o);
        }
        for d in w.divs.iter_mut() {
            d.in_combat = false;
        }
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let ex = m
            .segments
            .iter()
            .position(|s| s.own_state == 6)
            .expect("the exclave's stretch");
        let key = m.segments[ex].key.clone();
        let standing: Vec<String> = w
            .divs
            .iter()
            .filter(|d| d.state == Some(6))
            .map(|d| d.id.clone())
            .collect();
        assert!(!standing.is_empty());
        // every division stands under the group front attacking from the mainland
        let front: BTreeMap<String, FrontTask> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("G0".to_string(), 1)))
            .collect();
        let mut hops = Hops::new(&w);
        assert!(hops.cut_off(Some(1), 6) && !hops.cut_off(Some(1), 5) && !hops.cut_off(Some(6), 6));
        assert!(
            hops.cut_off(Some(6), 1),
            "from the exclave to the mainland is cut too"
        );
        // a read whose own states join only across the enemy (no own-to-own links in it) is no
        // map of exclaves: every piece is alike and nothing is cut
        let mut plain = Hops::new(&synth::line(6, 120, 3.0));
        assert!(!plain.cut_off(Some(1), 6) && !plain.cut_off(Some(6), 1));
        // the free force (no front task): the mainland's divisions; the exclave's under the front
        let free_front: BTreeMap<String, FrontTask> = front
            .iter()
            .filter(|(d, _)| standing.contains(d))
            .map(|(d, t)| (d.clone(), t.clone()))
            .collect();
        for (fr, label) in [(&front, "all front"), (&free_front, "mainland free")] {
            let ap = AllocParams {
                front: fr.clone(),
                ..Default::default()
            };
            let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
            let held: Vec<&String> = a
                .task
                .iter()
                .filter(|(_, t)| matches!(t, Task::Hold(k) if *k == key))
                .map(|(d, _)| d)
                .collect();
            assert!(
                held.iter().all(|d| standing.contains(d)),
                "{label}: the exclave held from across the enemy: {held:?}"
            );
            let need = m.segments[ex].need.max(m.segments[ex].need_if_war);
            let covered = a.covered.get(&key).copied().unwrap_or(0);
            assert!(!held.is_empty() && held.len() + covered >= need.min(standing.len()), "{label}: the exclave keeps what stands on it up to its need: {} + {covered} of {need}", held.len());
            assert!(
                a.quota.get(&key).map_or(0, |q| q.0) <= standing.len(),
                "{label}: a quota no division can reach: {:?}",
                a.quota.get(&key)
            );
            // the reserve never stands where the free divisions cannot march over own land
            if let Some(r) = a.reserve_at.as_ref() {
                assert_ne!(r, &key, "{label}: the reserve sent to the cut-off part");
            }
            let mut weak = m.clone();
            for s in weak.segments.iter_mut().filter(|s| s.own_state != 6) {
                s.defend.p = 1.0;
            }
            weak.segments[ex].defend.p = 0.0;
            let a = allocate(&w, &weak, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
            assert_ne!(
                a.reserve_at.as_ref(),
                Some(&key),
                "{label}: the weakest place is cut off: the reserve stays on the mainland"
            );
        }
        // the defence answer: the exclave emptied, its hold goes only to divisions that can reach it
        let mut empty = w.clone();
        for d in empty.divs.iter_mut().filter(|d| d.state == Some(6)) {
            d.state = Some(5);
        }
        let em = FrontModel::build(&empty, &TemplateBook::default(), &fp, &gr);
        let mut a = allocate(
            &empty,
            &em,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            10,
        );
        a.task
            .insert(empty.divs[0].id.clone(), Task::Hold(key.clone()));
        let mut seen = BTreeMap::new();
        let ans = super::super::defend::answer(
            &empty,
            &em,
            &a,
            &BTreeMap::new(),
            false,
            &super::super::defend::DefendParams::default(),
            &mut seen,
            10,
        );
        assert!(
            ans.intents.keys().all(|d| empty.divs[empty.div_index[d]]
                .state
                .is_some_and(|s| !hops.cut_off(Some(s), 6))),
            "{:?}",
            ans.records
        );
        assert!(
            ans.records.iter().any(|r| r["state"] == 6),
            "the exclave is answered (short): {:?}",
            ans.records
        );
        // the record names the exclave and what it kept
        let ap = AllocParams {
            front: front.clone(),
            ..Default::default()
        };
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        assert!(
            a.decisions.iter().any(|d| d["kind"] == "cut_off_border"
                && d["state"] == 6
                && d["kept"].as_u64() > Some(0)),
            "{:?}",
            a.decisions
        );
        assert!(
            !a.decisions
                .iter()
                .any(|d| d["kind"] == "cut_off_border" && d["state"] != 6),
            "{:?}",
            a.decisions
        );
        // THE OPERATION'S CLAIM DOES NOT EMPTY IT: every division the operation's (role attack),
        // the exclave still keeps what stands on it up to its need, the operation keeps the rest,
        // and the count of claims seen stays whole (no re-run every hour)
        let op: BTreeMap<String, (String, String)> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("op1".to_string(), "attack".to_string())))
            .collect();
        let a = allocate(&w, &m, &fp, &gr, &ap, &op, None, 10);
        let need = m.segments[ex].need.max(m.segments[ex].need_if_war);
        let held: Vec<&String> = a
            .task
            .iter()
            .filter(|(_, t)| matches!(t, Task::Hold(k) if *k == key))
            .map(|(d, _)| d)
            .collect();
        assert!(
            held.iter().all(|d| standing.contains(d)) && held.len() == need.min(standing.len()),
            "op-claimed exclave held {} of {need}: {:?}",
            held.len(),
            a.decisions
        );
        let row = a
            .decisions
            .iter()
            .find(|d| d["kind"] == "cut_off_border" && d["state"] == 6)
            .expect("cut row");
        assert_eq!(
            row["from_operation"].as_u64(),
            Some(held.len() as u64),
            "{row}"
        );
        assert!(
            w.divs
                .iter()
                .filter(|d| d.state != Some(6))
                .all(|d| matches!(a.task.get(&d.id), Some(Task::Op(..)))),
            "the operation keeps the mainland"
        );
        assert_eq!(
            a.task
                .values()
                .filter(|t| matches!(t, Task::Op(..)))
                .count()
                + a.claims_released,
            op.len()
        );
        // MISSING DATA IS NOT A CUT (a recorded war bed without the province graph read every
        // mainland border as reachable only across the enemy and released its front divisions):
        // with an own state's provinces unread no border is cut off, and the row says the read is missing
        let mut blind = w.clone();
        blind.provs.retain(|_, p| p.state != 3);
        let mut bh = Hops::new(&blind);
        assert!(!bh.cut_off(Some(1), 6) && bh.unmapped().contains(&3));
        let bm = FrontModel::build(&blind, &TemplateBook::default(), &fp, &gr);
        let a = allocate(&blind, &bm, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        assert!(
            a.war_due_kept.is_empty() && !a.decisions.iter().any(|d| d["kind"] == "cut_off_border"),
            "{:?}",
            a.decisions
        );
        assert!(
            a.decisions.iter().any(|d| d["kind"] == "reach_unread"
                && d["states"]
                    .as_array()
                    .is_some_and(|s| s.contains(&json!(3)))),
            "{:?}",
            a.decisions
        );
    }

    /// A war bed: the Polish preparation's group claim took every division standing on France's
    /// border (a joiner's) and 1-2 of its 9 stood there on the declaration day. A border of a war
    /// due keeps the divisions standing on it against a group claim, up to its war need, and
    /// the row says per border need, standing and held; with too few there, `war_due_short`.
    #[test]
    fn a_border_of_a_war_due_keeps_what_stands_on_it_against_a_group_claim() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let tag = m.segments[0].tag.clone();
        for s in m.segments.iter_mut() {
            s.relation = Relation::Peace;
        }
        let claims: BTreeMap<String, (String, String)> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("op_x".to_string(), "group".to_string())))
            .collect();
        let ap = AllocParams {
            war_due: [tag.clone()].into_iter().collect(),
            ..Default::default()
        };
        let before = allocate(&w, &m, &fp, &gr, &AllocParams::default(), &claims, None, 10);
        assert_eq!(before.free, 0, "the group claim takes every division");
        let a = allocate(&w, &m, &fp, &gr, &ap, &claims, None, 10);
        for s in m.segments.iter().filter(|s| s.tag == tag) {
            let want = s.need_if_war.max(s.need).min(s.own.len());
            let held = s
                .own
                .iter()
                .filter(
                    |i| matches!(a.task.get(&w.divs[**i].id), Some(Task::Hold(k)) if *k == s.key),
                )
                .count();
            assert!(
                held >= want,
                "{} keeps {held} of {want} standing there: {:?}",
                s.key,
                a.quota.get(&s.key)
            );
        }
        let row = a
            .war_due
            .iter()
            .find(|r| r["tag"] == tag.as_str())
            .expect("a war_due row");
        assert!(
            row["need"].as_u64().unwrap() > 0
                && row["standing"].as_u64().is_some()
                && row["kept_from_claims"].as_u64().unwrap() > 0,
            "{row}"
        );
        // too few standing and nothing free: the shortfall is said, never silent
        let mut thin = m.clone();
        for s in thin.segments.iter_mut().filter(|s| s.tag == tag) {
            s.own.truncate(1);
        }
        // too few standing: the operation's claim funds the border's shortfall first (row
        // cover_from_operation), never the fault
        let a = allocate(&w, &thin, &fp, &gr, &ap, &claims, None, 10);
        let row = a
            .decisions
            .iter()
            .find(|r| r["kind"] == "cover_from_operation")
            .expect("cover_from_operation");
        assert!(
            row["taken"].as_u64().unwrap() > 0 && row["unmet"] == json!(0),
            "{row}"
        );
        // and nothing the claim could give (every claimed division kept by a stretch elsewhere):
        // the shortfall is said, never silent
        let away = AllocParams {
            stretch: w
                .divs
                .iter()
                .map(|d| (d.id.clone(), [9999].into_iter().collect()))
                .collect(),
            ..ap.clone()
        };
        let a = allocate(&w, &thin, &fp, &gr, &away, &claims, None, 10);
        let f = a
            .faults
            .iter()
            .find(|f| f["fault"] == "war_due_short")
            .expect("war_due_short");
        assert!(f["borders"][0]["short"].as_u64().unwrap() > 0, "{f}");
    }

    /// COVER FUNDED BEFORE THE OPERATION CLAIMS (R39H-own36, decision_record :3128/:3170: the
    /// operation claimed 171 of 172 divisions and the joiner's border stood at 0 of its war need
    /// of 10 on the declaration day): with every division claimed and the war-due borders empty,
    /// the operation's claim shrinks by exactly the shortfall, and the row names what it gave up.
    #[test]
    fn the_operations_claim_shrinks_by_exactly_the_war_due_shortfall() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let tag = m.segments[0].tag.clone();
        for s in m.segments.iter_mut() {
            s.relation = Relation::Peace;
            s.own.clear();
            s.need = 2;
            s.need_if_war = 2;
        }
        let lacking: usize = m
            .segments
            .iter()
            .filter(|s| s.tag == tag)
            .map(|s| s.need_if_war)
            .sum();
        let claims: BTreeMap<String, (String, String)> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("op_x".to_string(), "attack".to_string())))
            .collect();
        let ap = AllocParams {
            war_due: [tag.clone()].into_iter().collect(),
            ..Default::default()
        };
        let ops = |a: &Allocation| {
            a.task
                .values()
                .filter(|t| matches!(t, Task::Op(..)))
                .count()
        };
        let before = allocate(&w, &m, &fp, &gr, &AllocParams::default(), &claims, None, 10);
        assert_eq!(
            ops(&before),
            claims.len(),
            "no war due: the operation keeps every claim"
        );
        let a = allocate(&w, &m, &fp, &gr, &ap, &claims, None, 10);
        let row = a
            .decisions
            .iter()
            .find(|r| r["kind"] == "cover_from_operation")
            .expect("a cover_from_operation row");
        assert_eq!(
            (
                row["lacking"].clone(),
                row["free_that_reach"].clone(),
                row["shortfall"].clone(),
                row["taken"].clone(),
                row["unmet"].clone()
            ),
            (
                json!(lacking),
                json!(0),
                json!(lacking),
                json!(lacking),
                json!(0)
            ),
            "{row}"
        );
        assert_eq!(
            ops(&a),
            claims.len() - lacking,
            "the claim shrinks by exactly the shortfall"
        );
        assert_eq!(
            a.claims_released, lacking,
            "the lane's re-run count stays whole"
        );
        assert!(
            row["from"]
                .as_array()
                .is_some_and(|f| f.iter().all(|x| x["operation"] == "op_x")),
            "{row}"
        );
        // the border the operation attacks is its own: no cover is taken for it
        let focused = AllocParams {
            focus: [tag.clone()].into_iter().collect(),
            ..ap.clone()
        };
        let a = allocate(&w, &m, &fp, &gr, &focused, &claims, None, 10);
        assert!(
            !a.decisions
                .iter()
                .any(|r| r["kind"] == "cover_from_operation"),
            "the operation's target border is the operation's"
        );
    }

    /// THE COVER ONCE CHOSEN STAYS CHOSEN (a war bed: a different 8 of the operation's divisions
    /// were released every few hours for three weeks before the war and none arrived): the
    /// divisions the previous allocation held on the short border are taken again, before nearer
    /// or lower-indexed ones.
    #[test]
    fn the_cover_taken_from_an_operation_is_the_same_divisions_every_pass() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let tag = m.segments[0].tag.clone();
        for s in m.segments.iter_mut() {
            s.relation = Relation::Peace;
            s.own.clear();
            s.need = 2;
            s.need_if_war = 2;
        }
        let claims: BTreeMap<String, (String, String)> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("op_x".to_string(), "group".to_string())))
            .collect();
        let ap = AllocParams {
            war_due: [tag.clone()].into_iter().collect(),
            ..Default::default()
        };
        let taken = |a: &Allocation| -> BTreeSet<String> {
            a.decisions
                .iter()
                .find(|r| r["kind"] == "cover_from_operation")
                .and_then(|r| r["from"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|x| x["division"].as_str().map(str::to_string))
                .collect()
        };
        let a0 = allocate(&w, &m, &fp, &gr, &ap, &claims, None, 10);
        let first = taken(&a0);
        assert!(!first.is_empty(), "{:?}", a0.decisions);
        // a previous pass that held other divisions (the last by id) on the short borders
        let short: Vec<String> = m
            .segments
            .iter()
            .filter(|s| s.tag == tag)
            .map(|s| s.key.clone())
            .collect();
        let mut prev = a0.clone();
        prev.task.clear();
        let mut ids: Vec<String> = w
            .divs
            .iter()
            .map(|d| d.id.clone())
            .filter(|d| !first.contains(d))
            .collect();
        ids.sort();
        let chosen: BTreeSet<String> = ids.iter().rev().take(first.len()).cloned().collect();
        for (k, d) in chosen.iter().enumerate() {
            prev.task
                .insert(d.clone(), Task::Hold(short[k % short.len()].clone()));
        }
        let a1 = allocate(&w, &m, &fp, &gr, &ap, &claims, Some(&prev), 10 + DAY);
        assert_eq!(
            taken(&a1),
            chosen,
            "the previous pass's cover is taken again: {:?}",
            a1.decisions
                .iter()
                .find(|r| r["kind"] == "cover_from_operation")
        );
        // and the next pass on this one takes the same again
        let a2 = allocate(&w, &m, &fp, &gr, &ap, &claims, Some(&a1), 10 + 2 * DAY);
        assert_eq!(taken(&a2), chosen);
    }

    /// THE GUARANTOR'S BORDER STANDS AT ITS ALLOCATION BEFORE AND AFTER THE DECLARATION (war beds:
    /// the guarantor's border stood at 1 of the 4-5 its allocation kept from the fourth war day on:
    /// on the declaration day the operation's claim grew over every division and the holder army's
    /// tasked divisions followed its long front elsewhere). Two borders: the target T attacked, its
    /// guarantor G on the other; every division claimed by the operation. Before the declaration
    /// (G a joiner, war-due) and on the declaration day (both at war) G's border holds its quota
    /// from the operation's claim, the re-run after the attack's assignment keeps it, and a holder
    /// division standing off G's state is sent there itself, never left to follow its army's line.
    #[test]
    fn a_guarantors_border_holds_its_allocation_before_and_after_the_declaration() {
        use crate::exec_units::control::{control, ControlParams, Intent, Ledger, OpIntents};
        // own 1 faces T (11), own 2 faces G (12), own 3 behind both; 2 already stand on G's border
        let w = synth::two_borders(
            &[(1, 8), (2, 2), (3, 10)],
            &[(11, "T", Some(4.0)), (12, "G", Some(8.0))],
            &[(1, 11), (2, 12), (1, 3), (2, 3)],
        );
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let war = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let gi = war
            .segments
            .iter()
            .position(|s| s.tag == "G")
            .expect("G's border");
        let gkey = war.segments[gi].key.clone();
        let claims: BTreeMap<String, (String, String)> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("op_t".to_string(), "attack".to_string())))
            .collect();
        let held = |a: &Allocation| {
            a.task
                .values()
                .filter(|t| matches!(t, Task::Hold(k) if *k == gkey))
                .count()
        };
        let keeps = |a: &Allocation| {
            a.screens
                .iter()
                .find(|x| x["key"] == gkey.as_str())
                .and_then(|x| x["keeps"].as_u64())
                .unwrap_or(0) as usize
        };
        // before the declaration: both at peace, T the operation's, G due with T's war (a joiner)
        let mut peace = war.clone();
        for s in peace.segments.iter_mut() {
            s.relation = Relation::Peace;
        }
        let due = AllocParams {
            focus: ["T".to_string()].into_iter().collect(),
            war_due: ["T".to_string(), "G".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let a0 = allocate(&w, &peace, &fp, &gr, &due, &claims, None, 10);
        let want0 = peace.segments[gi].need_if_war.max(peace.segments[gi].need);
        assert!(
            want0 > 2 && held(&a0) + a0.covered.get(&gkey).copied().unwrap_or(0) >= want0,
            "before the war G holds {} of its war need {want0}: {:?}",
            held(&a0),
            a0.screens
        );
        // the declaration day: both at war, nothing war-due any more, the operation claims all
        let at_war = AllocParams {
            focus: ["T".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let a1 = allocate(&w, &war, &fp, &gr, &at_war, &claims, Some(&a0), 10 + DAY);
        assert!(
            keeps(&a1) > 2,
            "G's screen keeps its hold need at war: {:?}",
            a1.screens
        );
        assert_eq!(
            held(&a1),
            keeps(&a1),
            "every division G's allocation keeps is tasked there: {:?}",
            a1.decisions
        );
        let row = a1
            .decisions
            .iter()
            .find(|r| r["kind"] == "cover_from_operation")
            .expect("the operation gives up G's cover");
        assert!(
            row["taken"].as_u64().unwrap() > 0
                && row["tags"]
                    .as_array()
                    .is_some_and(|t| t.contains(&json!("G"))),
            "{row}"
        );
        // after the attack's assignment (the next re-run, the same claims): G keeps it
        let a2 = allocate(
            &w,
            &war,
            &fp,
            &gr,
            &at_war,
            &claims,
            Some(&a1),
            10 + 2 * DAY,
        );
        assert_eq!(
            held(&a2),
            keeps(&a1),
            "the attack takes no cover division on the re-run"
        );
        // delivery: every G holder standing off G's state goes there itself, though its army is
        // the holder (the 2 already there): never left to follow its army's line
        let mut m = war.clone();
        m.segments[gi].own_provinces = vec![1201, 1202];
        let mut hops = Hops::new(&w);
        let c = control(
            &w,
            &m,
            &a1,
            &OpIntents::new(),
            &ControlParams::default(),
            &mut Ledger::default(),
            &mut hops,
            10 + DAY,
        );
        let off: Vec<&String> = a1
            .task
            .iter()
            .filter(|(d, t)| {
                matches!(t, Task::Hold(k) if *k == gkey) && w.divs[w.div_index[*d]].state != Some(2)
            })
            .map(|(d, _)| d)
            .collect();
        assert!(!off.is_empty(), "some holder stands off G's border");
        for d in off {
            assert!(
                matches!(c.intents.get(d), Some(Intent::Man { at }) if [1201, 1202].contains(at)),
                "{d}: {:?}",
                c.intents.get(d)
            );
        }
    }

    /// A STRETCH-KEPT DIVISION HOLDS ONLY INSIDE ITS STRETCH (R39H-own36: the allocation tasked a
    /// division the exclave's stretch kept with a hold on the main border; the lane's stretch guard
    /// dropped the order every hour): with the stretch map, the allocation hands it no hold outside
    /// its stretch's states, and the cover funding takes none of them.
    #[test]
    fn a_stretch_kept_division_gets_no_hold_outside_its_stretch() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let mut m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let tag = m.segments[0].tag.clone();
        for s in m.segments.iter_mut() {
            s.relation = Relation::Peace;
        }
        let base = AllocParams {
            war_due: [tag.clone()].into_iter().collect(),
            ..Default::default()
        };
        let held = |a: &Allocation, ids: &BTreeSet<String>| {
            a.task
                .iter()
                .filter(|(d, t)| ids.contains(*d) && matches!(t, Task::Hold(_)))
                .count()
        };
        let without = allocate(&w, &m, &fp, &gr, &base, &BTreeMap::new(), None, 10);
        // the divisions the allocation holds on the border without the map: now a stretch keeps them
        let kept: BTreeSet<String> = without
            .task
            .iter()
            .filter(|(_, t)| matches!(t, Task::Hold(_)))
            .map(|(d, _)| d.clone())
            .collect();
        assert!(
            !kept.is_empty(),
            "without the map they hold on the border (the fault)"
        );
        let ap = AllocParams {
            stretch: kept
                .iter()
                .map(|d| (d.clone(), [9999].into_iter().collect()))
                .collect(),
            ..base.clone()
        };
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        assert_eq!(
            held(&a, &kept),
            0,
            "a stretch-kept division gets no hold outside its stretch"
        );
        // nor on a re-run that keeps the previous holds
        let again = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &ap,
            &BTreeMap::new(),
            Some(&without),
            10 + DAY,
        );
        assert_eq!(
            held(&again, &kept),
            0,
            "the hysteresis keeps no hold outside the stretch"
        );
        // the cover funding takes no stretch-kept claim
        let claims: BTreeMap<String, (String, String)> = kept
            .iter()
            .map(|d| (d.clone(), ("op_x".to_string(), "attack".to_string())))
            .collect();
        let mut empty = m.clone();
        for s in empty.segments.iter_mut() {
            s.own.clear();
        }
        let only_kept = AllocParams {
            stretch: ap.stretch.clone(),
            ..base.clone()
        };
        let a = allocate(&w, &empty, &fp, &gr, &only_kept, &claims, None, 10);
        if let Some(row) = a
            .decisions
            .iter()
            .find(|r| r["kind"] == "cover_from_operation")
        {
            assert_eq!(row["taken"], json!(0), "{row}");
        }
        assert!(
            a.task
                .iter()
                .filter(|(d, _)| kept.contains(*d))
                .all(|(_, t)| matches!(t, Task::Op(..))),
            "every kept division stays the operation's"
        );
    }

    /// THE MAIN AXIS AT WAR IS COMPUTED FROM ALL DIVISIONS (role audit, link B): armour_axis was
    /// null in every allocation row of five wars (600/603/617/672/2302 rows; western bed DR:10037:
    /// 157 divisions on fronts, 6 free) because at war every division stands on a group front or
    /// is claimed by an operation and leaves the pool the axis is chosen from. The axis is a
    /// property of the war stretches, scored by what the breakthrough wins times its odds, not of
    /// the free remainder: with every division claimed it is still set, with a row naming the scores.
    #[test]
    fn the_main_axis_at_war_is_set_when_every_division_is_claimed() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let claims: BTreeMap<String, (String, String)> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("op_x".to_string(), "group".to_string())))
            .collect();
        let a = allocate(&w, &m, &fp, &gr, &AllocParams::default(), &claims, None, 10);
        assert_eq!(a.free, 0, "the recorded case: nothing free");
        assert!(
            a.armour_axis.is_some(),
            "the main axis is a property of the war stretches: {:?}",
            a.quota
        );
        let row = a
            .decisions
            .iter()
            .find(|d| d["kind"] == "main_axis")
            .expect("a row with the inputs");
        assert_eq!(row["chosen"], json!(a.armour_axis));
        assert_eq!(
            row["scored"].as_array().map(Vec::len),
            Some(m.segments.len())
        );
    }

    #[test]
    fn holds_come_first_and_the_rest_attacks_broadly_against_a_weak_enemy() {
        // 120 of ours against 3 per stretch: an extra attacker helps on every stretch, so every
        // stretch of a weak enemy is attacked (the broad offensive)
        let w = synth::line(6, 120, 3.0);
        let (m, a) = run(&w, None);
        assert_eq!(a.hold_shortfall, 0);
        for s in &m.segments {
            // an attacked stretch is held by its attackers (its holders join the attack quota)
            let q = a.quota[&s.key];
            assert!(q.0 + q.1 >= s.need.min(1), "{}: {q:?}", s.key);
        }
        let opened = a.quota.values().filter(|q| q.1 > 0).count();
        assert_eq!(
            opened,
            m.segments.len(),
            "a weak enemy is attacked everywhere: {:?}",
            a.quota
        );
        assert!(a.armour_axis.is_some());
        // fast divisions go to the armour axis first
        let axis = a.armour_axis.clone().unwrap();
        let fast_on_axis = a
            .task
            .iter()
            .filter(|(d, t)| w.divs[w.div_index[*d]].fast && **t == Task::Attack(axis.clone()))
            .count();
        assert!(fast_on_axis > 0);
    }

    /// A replay of a recorded war allocation: about 3.5 enemy divisions seen per stretch, the
    /// enemy reader's mean a little above it, its worst case (the whole unseen reserve
    /// concentrated) about 21 on every stretch, no own reserve to answer it. Every stretch
    /// charged the worst case and no allocation funded an attack. Attacks are sized on the
    /// mean (the reserve counted once across the stretches); holds keep the worst case.
    fn shape_of(a: &Allocation) -> String {
        eprintln!("[shapes] {:?}", a.decisions);
        a.decisions[0]["shape"].as_str().unwrap().to_string()
    }

    /// A strong enemy (10 a stretch) with two weak flank stretches (1 each).
    fn strong_with_weak_flanks() -> World {
        let mut w = synth::line(6, 90, 10.0);
        for e in [1001, 1006] {
            w.states.get_mut(&e).unwrap().enemy_divs = Some(1.0);
        }
        w
    }

    #[test]
    fn a_weak_enemy_is_met_with_the_broad_offensive() {
        let (_, a) = run(&synth::line(6, 120, 3.0), None);
        assert_eq!(a.decisions.len(), 1, "one decision row a front");
        assert_eq!(shape_of(&a), "broad", "{}", a.decisions[0]);
        assert!(
            a.decisions[0]["runner_up"].is_string()
                && a.decisions[0]["why"].as_str().unwrap().contains("over")
        );
    }

    #[test]
    fn a_strong_front_with_weak_flanks_is_met_with_concentration() {
        let (m, a) = run(&strong_with_weak_flanks(), None);
        let shape = shape_of(&a);
        assert!(
            shape == "spearhead" || shape == "encirclement",
            "{}",
            a.decisions[0]
        );
        let opened = a.quota.values().filter(|q| q.1 > 0).count();
        assert!(
            opened >= 1 && opened < m.segments.len(),
            "concentrated: {:?}",
            a.quota
        );
    }

    #[test]
    fn an_outnumbered_front_holds() {
        let (_, a) = run(&synth::line(6, 40, 14.0), None);
        assert_eq!(shape_of(&a), "hold", "{}", a.decisions[0]);
        assert!(a.quota.values().all(|q| q.1 == 0), "{:?}", a.quota);
    }

    #[test]
    fn a_forced_shape_is_obeyed() {
        let w = strong_with_weak_flanks();
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let ap = AllocParams::from_plan(&json!({"units": {"shapes": {"allowed": ["broad"]}}}));
        assert_eq!(ap.shapes.allowed, vec![Shape::Broad]);
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        assert_eq!(shape_of(&a), "broad");
        assert!(a.decisions[0]["runner_up"].is_null());
    }

    #[test]
    fn attacks_are_sized_on_the_reserve_share_not_the_worst_case() {
        let mut w = synth::line(6, 120, 3.0);
        let (m0, _) = run(&w, None);
        for s in &m0.segments {
            w.seg_threat.insert(s.key.clone(), (4.5, 21.0, 168));
        }
        w.reserve_state = None;
        let (m, a) = run(&w, None);
        for s in &m.segments {
            assert!(
                s.enemy_worst >= Some(21.0),
                "the worst case is kept (it sizes the reserve's answer): {:?}",
                s.enemy_worst
            );
            // what is seen plus the reinforcement that can reach it, never above the reader's mean
            let seen = s.enemy_seen.unwrap();
            let want = seen + (4.5 - seen).max(0.0).min(0.5 * seen.max(1.0));
            assert!(
                (s.enemy_attack.unwrap() - want).abs() < 1e-9 && want <= 4.5,
                "{}: {:?} vs {want}",
                s.key,
                s.enemy_attack
            );
        }
        let opened = a.quota.values().filter(|q| q.1 > 0).count();
        assert!(
            opened >= 1,
            "an attack is funded against the mean: {:?}",
            a.quota
        );
    }

    #[test]
    fn an_unreachable_confidence_funds_the_best_attack_and_says_so() {
        let w = synth::line(6, 120, 3.0);
        let fp = FrontParams {
            attack_confidence: 0.9999,
            ..FrontParams::default()
        };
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
            10,
        );
        assert!(
            a.quota.values().any(|q| q.1 > 0),
            "the best attack is funded: {:?}",
            a.quota
        );
        assert_eq!(a.faults.len(), 1, "{:?}", a.faults);
        assert_eq!(a.faults[0]["fault"], "no_attack_funded");
        assert!(a.faults[0]["best_p"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn too_few_divisions_reports_the_shortfall_and_attacks_nothing() {
        let w = synth::line(10, 8, 4.0);
        let (_, a) = run(&w, None);
        assert!(a.hold_shortfall > 0);
        assert!(a.quota.values().all(|q| q.1 == 0));
    }

    #[test]
    fn a_rerun_on_the_same_front_moves_nothing() {
        let w = synth::line(6, 120, 3.0);
        let (_, a) = run(&w, None);
        let (_, b) = run(&w, Some(&a));
        assert_eq!(b.moved, 0);
        assert_eq!(a.task, b.task);
    }

    #[test]
    fn a_small_change_keeps_almost_every_task() {
        let w = synth::line(6, 120, 3.0);
        let (m1, a) = run(&w, None);
        let mut w2 = w.clone();
        // two more enemy divisions seen on one state
        w2.states.get_mut(&1003).unwrap().enemy_divs = Some(5.0);
        let (m2, b) = run(&w2, Some(&a));
        // the divisions the higher need asks for, each moved once, and as many again for the
        // gaps their departure opens: nothing beyond that is churn
        let extra: usize = m2
            .segments
            .iter()
            .map(|s| s.need.saturating_sub(m1.segments[m1.by_key[&s.key]].need))
            .sum();
        // attacks the stronger enemy made unworthy release their divisions: those moves are the
        // answer, not churn
        let dropped: usize = b
            .quota
            .iter()
            .map(|(k, q)| a.quota.get(k).map_or(0, |p| p.1.saturating_sub(q.1)))
            .sum();
        let diff: Vec<String> = b
            .task
            .iter()
            .filter_map(|(d, t)| {
                a.task
                    .get(d)
                    .filter(|q| *q != t)
                    .map(|q| format!("{d}: {q:?} -> {t:?}"))
            })
            .collect();
        assert!(b.moved <= extra + dropped, "moved {} for {} more needed and {dropped} attackers released: {diff:?} quotas {:?} -> {:?}", b.moved, extra, a.quota, b.quota);
    }

    #[test]
    fn operation_claims_are_never_reallocated() {
        let w = synth::line(4, 60, 2.0);
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let mut claims = BTreeMap::new();
        claims.insert("d3".to_string(), ("op1".to_string(), "close".to_string()));
        let a = allocate(&w, &m, &fp, &gr, &AllocParams::default(), &claims, None, 1);
        assert_eq!(a.task["d3"], Task::Op("op1".into(), "close".into()));
    }

    fn army(name: &str, n: usize, group: Option<&str>, w: &mut World, state: u32) {
        let mut a = Army {
            name: name.into(),
            group: group.map(str::to_string),
            limit: 24,
            ..Default::default()
        };
        for k in 0..n {
            let i = w.divs.len();
            w.divs.push(crate::exec_units::world::Div {
                id: format!("{name}-{k}"),
                army: Some(name.into()),
                state: Some(state),
                ..Default::default()
            });
            a.divs.push(i);
        }
        a.states.insert(state, n as u32);
        w.army_index.insert(name.into(), w.armies.len());
        w.armies.push(a);
    }

    /// Apply structure orders to the world (what the game would do).
    fn apply(w: &mut World, p: &StructPlan) {
        for (o, _) in &p.orders {
            match o {
                StructOrder::Merge { from, into } => {
                    let (f, t) = (w.army_index[from], w.army_index[into]);
                    let moved = std::mem::take(&mut w.armies[f].divs);
                    w.armies[t].divs.extend(moved);
                }
                StructOrder::Detach {
                    from,
                    into,
                    divisions,
                } => {
                    let (f, t) = (w.army_index[from], w.army_index[into]);
                    let ids: Vec<usize> = divisions
                        .iter()
                        .map(|d| w.divs.iter().position(|x| &x.id == d).unwrap())
                        .collect();
                    w.armies[f].divs.retain(|d| !ids.contains(d));
                    w.armies[t].divs.extend(ids);
                }
                StructOrder::Join { armies, group } => {
                    for a in armies {
                        let i = w.army_index[a];
                        w.armies[i].group = Some(group.clone());
                    }
                }
                StructOrder::Group { armies } => {
                    let g = format!("G{}", w.groups.len());
                    for a in armies {
                        let i = w.army_index[a];
                        w.armies[i].group = Some(g.clone());
                    }
                    w.groups.push(crate::exec_units::world::Group {
                        name: g,
                        limit: 5,
                        armies: armies.clone(),
                        ..Default::default()
                    });
                }
            }
        }
    }

    #[test]
    fn structure_converges_without_churn() {
        // a recorded shape: one army far over its limit, many small armies, most ungrouped
        let mut w = World::default();
        army("Big", 46, Some("G0"), &mut w, 1);
        for k in 0..9 {
            army(
                &format!("Small{k}"),
                2 + k % 3,
                None,
                &mut w,
                1 + k as u32 % 3,
            );
        }
        army("Mid", 12, None, &mut w, 2);
        w.groups.push(crate::exec_units::world::Group {
            name: "G0".into(),
            limit: 5,
            armies: vec!["Big".into()],
            ..Default::default()
        });
        let none = BTreeSet::new();
        // StructOrder has no variant that creates an army: an army is never made to be dissolved
        let mut last = potential(&w, &none);
        for _round in 0..6 {
            let p = structure(&w, &none, &none);
            if p.orders.is_empty() {
                break;
            }
            apply(&mut w, &p);
            w.armies.retain(|a| !a.divs.is_empty());
            w.army_index = w
                .armies
                .iter()
                .enumerate()
                .map(|(i, a)| (a.name.clone(), i))
                .collect();
            let now = potential(&w, &none);
            assert!(now < last, "the potential falls: {last:?} -> {now:?}");
            last = now;
        }
        assert!(w.armies.iter().all(|a| a.divs.len() <= a.limit as usize));
        let divs: usize = w.armies.iter().map(|a| a.divs.len()).sum();
        assert!(
            w.armies.len() <= divs.div_ceil(24) + 1,
            "{} armies for {divs}",
            w.armies.len()
        );
        let final_plan = structure(&w, &none, &none);
        assert!(final_plan.orders.is_empty(), "{:?}", final_plan.orders);
    }

    /// The failed Polish war bed's structure (STATE-split1: hours 60791082-60791090): a cover army
    /// on the western border, an attack army on the target's border, a 2-division interior army a
    /// stale order created, then the field armies behind the line. `pre`: the cover army and the
    /// small interior army already formed one group (the failed run's hour 60791087).
    fn split_world(
        order: &[usize],
        pre: bool,
    ) -> (World, BTreeMap<u32, Side>, BTreeMap<String, usize>) {
        let spec: [(&str, usize, u32); 7] = [
            ("Cover", 20, 978),
            ("Attack", 10, 10),
            ("Small", 2, 75),
            ("F4", 12, 76),
            ("F5", 12, 77),
            ("F6", 12, 78),
            ("F7", 12, 79),
        ];
        let mut w = World::default();
        for &k in order {
            let (n, d, s) = spec[k];
            let g = (pre && (n == "Cover" || n == "Small")).then_some("AG1");
            army(n, d, g, &mut w, s);
        }
        if pre {
            w.groups.push(crate::exec_units::world::Group {
                name: "AG1".into(),
                limit: 5,
                armies: vec!["Cover".into(), "Small".into()],
                ..Default::default()
            });
        }
        let sides: BTreeMap<u32, Side> = [(978, Side::Screen), (10, Side::Attack)]
            .into_iter()
            .collect();
        // the western border's hold need (the bed's war_due row: need 13), the attack's even share
        let hold: BTreeMap<String, usize> = spec
            .iter()
            .map(|(n, _, s)| (n.to_string(), if *s == 978 { 13 } else { 8 }))
            .collect();
        (w, sides, hold)
    }

    /// Run the structure to rest; per army with divisions, its group's real side (none: ungrouped).
    fn settle(
        mut w: World,
        sides: &BTreeMap<u32, Side>,
        hold: &BTreeMap<String, usize>,
    ) -> BTreeMap<String, Option<Side>> {
        for _ in 0..8 {
            let p = structure_sided(&w, &BTreeSet::new(), &BTreeSet::new(), hold, sides);
            if p.orders.is_empty() {
                break;
            }
            apply(&mut w, &p);
            for g in w.groups.iter_mut() {
                g.armies = w
                    .armies
                    .iter()
                    .filter(|a| a.group.as_deref() == Some(g.name.as_str()))
                    .map(|a| a.name.clone())
                    .collect();
            }
        }
        w.armies
            .iter()
            .filter(|a| !a.divs.is_empty())
            .map(|a| {
                (
                    a.name.clone(),
                    a.group.as_ref().and_then(|g| group_real_side(&w, g, sides)),
                )
            })
            .collect()
    }

    /// AN ARMY WITHOUT A SIDE DECIDES NOTHING; ARMIES OF DIFFERENT SIDES NEVER SHARE A GROUP; THE
    /// STRUCTURE CONVERGES TO ONE RESULT WHATEVER ORDER THE ARMIES ARRIVE IN (the failed bed: the
    /// small interior army paired with the cover army, every later army joined that group and its
    /// cover front claimed 97 divisions). Every permutation, with and without the wrongly formed
    /// group: no army behind the line ends in the cover's group, and the cover keeps its own.
    #[test]
    fn group_sides_follow_real_borders_whatever_the_army_order() {
        let mut orders: Vec<Vec<usize>> = vec![
            (0..7).collect(),
            (0..7).rev().collect(),
            vec![2, 0, 3, 4, 1, 5, 6],
            vec![2, 0, 1, 6, 5, 4, 3],
            vec![3, 4, 5, 6, 2, 0, 1],
        ];
        orders.push(vec![0, 2, 6, 3, 5, 1, 4]);
        let mut seen: Option<BTreeMap<String, Option<Side>>> = None;
        for pre in [false, true] {
            for o in &orders {
                let (w, sides, hold) = split_world(o, pre);
                let got = settle(w, &sides, &hold);
                for (a, s) in &got {
                    if a == "Cover" {
                        assert_ne!(*s, Some(Side::Attack), "order {o:?} pre {pre}: the cover army is in the attack's group: {got:?}");
                    } else {
                        assert_ne!(*s, Some(Side::Screen), "order {o:?} pre {pre}: {a} (attack or behind the line) ended in the cover's group: {got:?}");
                    }
                }
                // (which field army merges into which may follow the order; the cover side may not)
                // (the cover army alone: ungrouped, or the one army left in the wrongly formed group)
                let cover_of = |g: &BTreeMap<String, Option<Side>>| -> usize {
                    g.iter()
                        .filter(|(a, s)| *a != "Cover" && **s == Some(Side::Screen))
                        .count()
                };
                if let Some(prev) = &seen {
                    assert_eq!(cover_of(&got), cover_of(prev), "order {o:?} pre {pre}: the cover side depends on the order: {got:?} vs {prev:?}");
                }
                seen = Some(got);
            }
        }
        // the cover's own hold need unmet: the interior army stays in the cover group, said (UNKNOWN or short)
        let (w, sides, mut hold) = split_world(&[0, 1, 2, 3, 4, 5, 6], true);
        hold.insert("Cover".into(), 40);
        // (the field armies are task armies here, so the small one is not merged away first)
        let tasked: BTreeSet<String> = ["Attack", "F4", "F5", "F6", "F7"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let p = structure_sided(&w, &tasked, &BTreeSet::new(), &hold, &sides);
        assert!(
            p.kept
                .iter()
                .any(|(g, why)| g == "AG1" && why.contains("hold need 40")),
            "{:?}",
            p.kept
        );
        hold.remove("Cover");
        let p = structure_sided(&w, &tasked, &BTreeSet::new(), &hold, &sides);
        assert!(
            p.kept
                .iter()
                .any(|(g, why)| g == "AG1" && why.contains("UNKNOWN")),
            "{:?}",
            p.kept
        );
    }

    /// The bed's break: a cover army of 23 (20 held on the western border, 3 not) still standing
    /// on the attack's border is a formed cover (most of it held) and is never joined to the
    /// attacking group; read as before (every division held), it joined that group.
    #[test]
    fn a_mostly_held_cover_army_on_the_attack_border_is_never_grouped() {
        let mut w = World::default();
        army("Cover", 23, None, &mut w, 10);
        army("Attack", 10, Some("AG2"), &mut w, 10);
        w.groups.push(crate::exec_units::world::Group {
            name: "AG2".into(),
            limit: 5,
            armies: vec!["Attack".into()],
            ..Default::default()
        });
        let sides: BTreeMap<u32, Side> = [(978, Side::Screen), (10, Side::Attack)]
            .into_iter()
            .collect();
        let held: Vec<String> = (0..20).map(|k| format!("Cover-{k}")).collect();
        let hold_ids: BTreeSet<&str> = held.iter().map(String::as_str).collect();
        let joins_cover = |p: &StructPlan| {
            p.orders.iter().any(|(o, _)| matches!(o, StructOrder::Join { armies, .. } if armies.iter().any(|a| a == "Cover")))
        };
        // all-held reading (the old rule): not a cover, joined to the attack's group
        let all_held: Vec<String> = w
            .armies
            .iter()
            .filter(|x| {
                x.divs
                    .iter()
                    .all(|i| hold_ids.contains(w.divs[*i].id.as_str()))
            })
            .map(|x| x.name.clone())
            .collect();
        assert!(all_held.is_empty());
        let p = structure_sided(
            &w,
            &all_held.iter().cloned().collect(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            &sides,
        );
        assert!(joins_cover(&p), "the failure this guards: {:?}", p.orders);
        // most held: a formed cover, kept out of every structure order
        let covers = cover_armies(&w, &hold_ids, &BTreeSet::new());
        assert_eq!(covers, vec!["Cover".to_string()]);
        let p = structure_sided(
            &w,
            &covers.iter().cloned().collect(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            &sides,
        );
        assert!(!joins_cover(&p), "{:?}", p.orders);
        // half held or fewer: not a cover (the attack keeps an army it mostly owns)
        let half: BTreeSet<&str> = held[..11].iter().map(String::as_str).collect();
        assert!(cover_armies(&w, &half, &BTreeSet::new()).is_empty());
        // a cover of the last pass stays one while any division of it is held; none held: free
        let before: BTreeSet<String> = covers.iter().cloned().collect();
        assert_eq!(cover_armies(&w, &half, &before), vec!["Cover".to_string()]);
        assert!(cover_armies(&w, &BTreeSet::new(), &before).is_empty());
    }

    #[test]
    fn busy_and_task_armies_are_left_alone() {
        let mut w = World::default();
        army("Strike", 3, None, &mut w, 1);
        army("Landing", 2, None, &mut w, 1);
        army("Line", 10, None, &mut w, 1);
        let tasks: BTreeSet<String> = ["Landing".to_string()].into();
        let busy: BTreeSet<String> = ["Strike".to_string()].into();
        let p = structure(&w, &tasks, &busy);
        for (o, _) in &p.orders {
            if let StructOrder::Merge { from, into } = o {
                assert!(
                    from != "Strike" && into != "Strike" && from != "Landing" && into != "Landing"
                );
            }
        }
    }

    #[test]
    fn groups_have_no_cap_of_two() {
        let mut w = World::default();
        for k in 0..15 {
            army(&format!("A{k}"), 24, None, &mut w, 1 + k as u32);
        }
        let p = structure(&w, &BTreeSet::new(), &BTreeSet::new());
        let groups = p
            .orders
            .iter()
            .filter(|(o, _)| matches!(o, StructOrder::Group { .. }))
            .count();
        assert_eq!(groups, 3);
        assert_eq!(p.needed_groups, 3);
    }

    /// THE SUPPLY BOUND ON ATTACKERS (a war bed: stretch 86:POL was given 19 attackers at supply
    /// 0.087 and supply was not in its missing list): with each stretch's own provinces carrying
    /// nothing above those standing there, no stretch's attack quota passes what stands, the cut
    /// divisions are the named reserve (`supply_bound_cut`), each stretch has a `supply_bound` row
    /// with its inputs; an unread supply cuts nothing and is named.
    #[test]
    fn attackers_on_a_stretch_never_pass_what_its_supply_carries() {
        let mut w = synth::line(3, 90, 2.0);
        // most of the army stands behind the line (no border state): the shape sends them forward
        for d in w.divs.iter_mut().skip(6) {
            d.state = None;
            d.province = None;
        }
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let unread = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            10,
        );
        let attack = |a: &Allocation| a.quota.values().map(|q| q.1).sum::<usize>();
        assert!(
            attack(&unread) > 6,
            "the test needs an attack beyond those standing: {:?}",
            unread.quota
        );
        let sb = |a: &Allocation| -> Vec<Value> {
            a.decisions
                .iter()
                .filter(|d| d["kind"] == "operation_shape")
                .flat_map(|d| d["supply_bound"].as_array().cloned().unwrap_or_default())
                .collect()
        };
        let rows = sb(&unread);
        assert!(
            !rows.is_empty() && rows.iter().all(|r| r["cut"] == 0 && r["bound"].is_null()),
            "unread supply: named, nothing cut: {rows:?}"
        );
        assert!(
            rows.iter().all(|r| r["inputs"]["unknown"]
                .as_array()
                .is_some_and(|u| !u.is_empty())),
            "{rows:?}"
        );
        // the supply of every own province carries no division at the low line
        let provs: Vec<Value> = m
            .segments
            .iter()
            .flat_map(|s| s.own_provinces.iter())
            .map(|p| json!({"province_id": p, "supply": 0.0, "demand": 1.0}))
            .collect();
        let divs: Vec<Value> = m.segments.iter().filter_map(|s| s.own_provinces.first()).map(|p| json!({"id": format!("sd{p}"), "province_id": p, "supply_ratio": 0.1, "supply_need": 1.0})).collect();
        let sp = super::super::theatre::SupplyPicture::of(
            &json!({"defines": {"LOW_SUPPLY": 0.5}, "provinces": provs, "divisions": divs}),
        )
        .expect("a supply picture");
        let ap = AllocParams {
            supply: Some(sp),
            resources: Some(json!({"fuel": {"ratio": 0.5}})),
            ..AllocParams::default()
        };
        let a = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 10);
        let rows = sb(&a);
        let n = |r: &Value, k: &str| r[k].as_u64().unwrap() as usize;
        for r in &rows {
            let q = a
                .quota
                .get(r["stretch"].as_str().unwrap())
                .copied()
                .unwrap_or((0, 0));
            assert!(
                n(r, "attackers") == 0
                    || n(r, "attackers") + n(r, "held") + n(r, "front") <= n(r, "bound"),
                "attackers above the bound: {r}"
            );
            assert!(
                q.1 <= (n(r, "bound") - n(r, "front").min(n(r, "bound"))).max(n(r, "held")),
                "quota {q:?} above the bound: {r}"
            );
        }
        let cut: u64 = rows.iter().map(|r| r["cut"].as_u64().unwrap()).sum();
        assert!(
            cut > 0
                && rows
                    .iter()
                    .all(|r| r["bound"].is_number() && r["inputs"]["fuel_ratio"] == json!(0.5)),
            "{rows:?}"
        );
        let reserve = a.reserve.as_ref().expect("a reserve row");
        assert_eq!(reserve["supply_bound_cut"], json!(cut), "{reserve}");
        // a re-run's band never lifts the quota back above the bound
        let again = allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), Some(&unread), 11);
        for r in &sb(&again) {
            let q = again
                .quota
                .get(r["stretch"].as_str().unwrap())
                .copied()
                .unwrap_or((0, 0));
            assert!(
                q.1 <= (n(r, "bound") - n(r, "front").min(n(r, "bound"))).max(n(r, "held")),
                "the band lifted the attack to {} over the bound: {r}",
                q.1
            );
        }
    }

    /// A SECURITY DIVISION HOLDS AND GUARDS ONLY (its role never attacks): with half the army
    /// security, the attack still gets attackers and none of them is a security division
    #[test]
    fn security_divisions_are_never_given_an_attack() {
        let mut w = synth::line(6, 200, 2.0);
        let n = w.divs.len();
        for d in w.divs.iter_mut().take(n / 2) {
            d.role = super::super::world::Role::Security;
        }
        let (_, a) = run(&w, None);
        let attackers: Vec<&String> = a
            .task
            .iter()
            .filter(|(_, t)| matches!(t, Task::Attack(_)))
            .map(|(d, _)| d)
            .collect();
        assert!(
            !attackers.is_empty(),
            "the attack is still funded: {:?}",
            a.decisions
        );
        for d in attackers {
            assert!(
                w.divs[w.div_index[d]].role.attacks(),
                "{d} is a security division given an attack"
            );
        }
    }

    /// WAITING AT WAR COSTS WHAT IS READ: with nothing read of the enemy's growth the wait is
    /// priced against the enemy's worst case and a weak enemy is attacked now; with the growth
    /// read the wait is weighed, and an enemy that grows faster makes it worth less
    #[test]
    fn waiting_at_war_is_weighed_against_what_the_enemy_gains_meanwhile() {
        let w = synth::line(6, 120, 3.0);
        let shape = |a: &Allocation| {
            a.decisions
                .iter()
                .find(|d| d["kind"] == "operation_shape")
                .cloned()
                .expect("a shape row")
        };
        let (m, a) = run(&w, None);
        let r = shape(&a);
        assert!(
            r["wait"]["growth_priced_at"]
                .as_str()
                .is_some_and(|x| x.starts_with("UNKNOWN")),
            "{r}"
        );
        assert_ne!(
            r["shape"], "hold",
            "a weak enemy is attacked now when the wait counts the unread growth against it: {r}"
        );
        let tag = m.segments[0].tag.clone();
        // no plan stands: with the growth read the later attack is still priced (a preparation
        // funds the force a plan needs; waiting for a plan that no force makes was a deadlock)
        let mut g = w.clone();
        g.enemy_growth.insert(tag.clone(), (Some(0.0), None));
        let r = shape(&run(&g, None).1);
        assert_eq!(r["wait"]["plan_stands"], false, "{r}");
        assert!(r["wait"]["later_value"].is_number(), "{r}");
        // a plan stands on the line and the army stands still: the wait is weighed
        for a in g.armies.iter_mut() {
            a.orders = vec![PlanOrder {
                kind: "front".into(),
                ..Default::default()
            }];
            a.executing = false;
            a.planning = 0.0;
        }
        let still = shape(&run(&g, None).1);
        assert_eq!(still["wait"]["plan_stands"], true, "{still}");
        assert!(
            still["wait"]["wait_days"].as_f64().unwrap() > 0.0,
            "{still}"
        );
        let mut grows = g.clone();
        grows.enemy_growth.insert(tag.clone(), (Some(3.0), None));
        let fast = shape(&run(&grows, None).1);
        assert!(
            fast["wait"]["foes_after_wait"].as_u64() > still["wait"]["foes_after_wait"].as_u64(),
            "{fast} vs {still}"
        );
        let later = |r: &Value| {
            r["wait"]["later_value"]
                .as_f64()
                .unwrap_or(f64::NEG_INFINITY)
        };
        assert!(
            later(&fast) <= later(&still),
            "a faster-growing enemy makes waiting worth less: {} vs {}",
            later(&fast),
            later(&still)
        );
        // its faction's growth comes to the same war; one member unread is UNKNOWN for all
        let mut ally = g.clone();
        ally.enemy_growth
            .insert(tag.clone(), (Some(0.0), Some("axis".into())));
        ally.enemy_growth
            .insert("ALLY".into(), (None, Some("axis".into())));
        let r = shape(&run(&ally, None).1);
        assert!(
            r["wait"]["enemy_growth_a_day"].is_null()
                && r["wait"]["growth_priced_at"]
                    .as_str()
                    .is_some_and(|x| x.starts_with("UNKNOWN")),
            "{r}"
        );
    }
}
