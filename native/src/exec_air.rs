//! The air lane of the executor core: every wing's base and mission, decided from the picture
//! each time the air, the wars or the units lane's operations change.
//!
//! - The operations come from the units lane (its memory row `units:operation`: each operation's
//!   objective, and when given its enemies and border). This lane never picks an axis of its
//!   own: the axis is the enemy states in contact with the operation's border, the nearest to
//!   its objective first, grouped by strategic air region (the game flies missions over regions).
//! - Before the declaration (an operation prepared ahead) and at war, wings move to own air bases
//!   in range of the axis, fighters take air superiority and close support its regions, spread
//!   over them by the contact each region has. Bombers take the mission of their type over the
//!   main axis region.
//! - Missions follow the front: a wing already flying its mission over a region of the axis is
//!   left alone. Only a wing standing by, training, or over a region the axis left gets an order,
//!   so nothing is re-ordered hour by hour.
//! - Where the region read shows the enemy holding more air power than we do over an axis region,
//!   the fighters go there first. Close support leaves it for a region we hold, or holds when no
//!   axis region is held. While the enemy holds the air over a region our attacks fight in, the
//!   fighters over a region we hold beyond the plan's `air.hold_share` move there, and no fighter
//!   leaves the land axis for a sea or strategic candidate ([`spare_fighters`], [`land_of`]).
//! - The day row records the superiority read per fought region (both sides' power, our share).
//! - In peace with no operation, wings train while the fuel covers an operation's deadline.
//! - A wing with a role left standing by is a fault row that says why.
//! - An enemy's states are read the hour it enters the axis, and nothing is flown over it before:
//!   without its regions every contact state is a region of its own, and the game refuses a wing
//!   sent over a region it already flies. A base's read full-cover range is reach for certain.
//! - The game's refusal of a wing over a region (training: no region) stands while the wing keeps
//!   its base; a handback or a busy input is asked again a game day on; "already stands" is flown.
//! - The plan's air rows (`air_plan`: a mission over a region, sea regions too, with its planes
//!   and base) whose condition the picture shows holding take their wings first; a war no
//!   operation fights joins the axis after the operations. A row the picture cannot judge is
//!   recorded with its condition and the states it names are read.
//!
//! Pure over the picture, its memory and its outcomes: no tool call, no pause, no speed.
use crate::exec_core::{Decision, Lane, Memory, Order, Outcome, Picture, Result_};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

type GameHour = i64;
const DAY: GameHour = 24;

/// The units lane's memory row of the operations it runs (see exec_units::lane).
pub const OPERATION_ROW: &str = "units:operation";
const STATES: &str = "hoi4_states";
const REGIONS: &str = "hoi4_air_regions";
const MISSION: &str = "hoi4_air_mission";
const REBASE: &str = "hoi4_air_rebase";
const HOLD: &str = "hoi4_air_hold";
/// The fuel stock and capacity (the training budget), read once a game day in peace.
const RESOURCES: &str = "hoi4_resources";
/// The most wings one order names (the air tools' bound).
const BATCH: usize = 24;
/// The region key of a refusal for a mission flown over no region (training).
const NO_REGION: i64 = 0;

/// The id prefix of the rows a landing asks (the air over its crossing and beachhead).
const INVASION_ROW: &str = "invasion ";

/// A refusal that stands while the wing keeps its base: the game's own check, or the module's
/// reading of the game (range, base room). Any other refusal (the module handing the order back,
/// the input busy, the core's own guards) is asked again a game day on.
fn standing_refusal(code: &str) -> bool {
    [
        "refused_by_game_check",
        "region_out_of_range",
        "action_not_applied",
        "air_base_full",
    ]
    .iter()
    .any(|c| code.contains(c))
}

/// The game answers that the order already stands: the wing flies it.
fn already_flown(code: &str) -> bool {
    ["already_stands", "nothing_to_change"]
        .iter()
        .any(|c| code.contains(c))
}

/// A state's map facts (hoi4_states rows).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geo {
    pub x: f64,
    pub z: f64,
    pub region: Option<i64>,
    pub owner: String,
    pub controller: String,
}

/// One own wing as the air section reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Wing {
    pub name: String,
    /// the airframe (the air read's `aircraft_type`)
    pub kind: String,
    pub role: Option<&'static str>,
    pub planes: i64,
    pub base_id: i64,
    pub base_state: i64,
    pub range_km: f64,
    /// the region it flies over (None: standing by or training)
    pub region: Option<i64>,
    pub missions: Vec<String>,
    pub standing_by: bool,
    pub attached: bool,
    pub transferring: bool,
}

impl Wing {
    fn training(&self) -> bool {
        self.missions.iter().any(|m| m == "training")
    }
}

/// An own air base.
#[derive(Clone, Debug, PartialEq)]
pub struct Base {
    pub state: i64,
    pub free: i64,
    /// per region, the range that covers all of it from this base (the air read's `reach_full_km`)
    pub full_km: BTreeMap<i64, f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// no operation and no war: wings train
    Peace,
    /// an operation prepared ahead of its declaration: wings base and take its regions now
    Prepare,
    War,
}

/// One region of the axis, main first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisRegion {
    /// the strategic region (the state's id negated when its region is not known)
    pub region: i64,
    /// the state the mission names: the contact state of this region nearest the objective
    pub target: i64,
    /// the contact states in it (its weight)
    pub contact: usize,
    /// our share of the air power over it, as the region read shows it (None: not shown)
    pub our_pct: Option<f64>,
    /// our divisions engaged in the battles we attack in it within the last game day (its value
    /// to the offensive: where our attacks fight)
    pub fight: usize,
    /// our and the enemy's air power over it, as the region read shows them (None: not shown)
    pub power: Option<(f64, f64)>,
    /// the close air support planes the game lets into the battles we attack in it within the last
    /// game day (hoi4_battles `attacker.cas_planes_max`: NMilitary.LAND_AIR_COMBAT_MAX_PLANES_PER_ENEMY_WIDTH
    /// x the enemy's engaged width), summed; None: no such battle read
    pub cas_cap: Option<i64>,
    /// the main effort of the ground attack ([`mark_main`])
    pub main: bool,
    /// an operation's contact region: our attack is due in it (the units lane's operation row
    /// draws it); a region no operation's border reaches is not
    pub due: bool,
}

impl AxisRegion {
    /// The enemy holds more air power over it than we do.
    fn lost(&self) -> bool {
        self.our_pct.is_some_and(|p| p < 50.0)
    }

    /// Close support can work over it: we do not lose the air there, or our fighters contest it
    /// (our read power over it is above none). Close support under an enemy sky our fighters fight
    /// for still hits the battles; under one nobody contests it is shot down for nothing. A live
    /// 1940 war: every close support wing was held while our 400 fighters fought 1,100 over the
    /// main attack (25-28% ours), so the attack had none for months.
    fn support_works(&self) -> bool {
        !self.lost() || self.power.is_some_and(|(ours, _)| ours > 0.0)
    }

    /// Our attacks fight in it and our share of its air is under `hold` (the plan's
    /// `air.hold_share`): the fighters concentrate here before any other region keeps more than
    /// it needs.
    fn short(&self, hold: f64) -> bool {
        self.fight > 0 && self.our_pct.is_some_and(|p| p / 100.0 < hold)
    }

    /// No attack of ours fights in it yet, one is due (an operation's contact region) and the
    /// enemy holds more of its air: the fighters spare once the executing attacks are served go
    /// here. The bar is one half, not the hold share: the band between them keeps a wing from
    /// going back and forth between two quiet regions near the line. An unread share is not short.
    fn due_short(&self) -> bool {
        self.fight == 0 && self.due && self.lost()
    }
}

/// THE AIR OVER THE FOUGHT REGIONS IS WON FIRST: the plan's `air.hold_share`, our share of the air
/// power over a region (0.5..1) at which fighters over it are spare for a fought region the enemy
/// holds the air over. Below one half the region is the enemy's; the default is the share the
/// campaign audits score superiority over the fought regions by.
pub fn hold_share(plan: &Value) -> f64 {
    plan["air"]["hold_share"]
        .as_f64()
        .unwrap_or(HOLD_SHARE)
        .clamp(0.5, 0.95)
}

/// The default of `air.hold_share`.
const HOLD_SHARE: f64 = 0.6;

/// An operation as the units lane publishes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Operation {
    pub id: String,
    pub objective: Option<i64>,
    pub enemies: Vec<String>,
    pub border: Vec<i64>,
    pub deadline: Option<GameHour>,
    /// the enemy states the operation's main attack drives into, best first (the units lane's
    /// `main_axis`: the attacking armies' stretch it weights most); empty: not published, the air
    /// lane takes the region where the most of our divisions attack
    pub main_axis: Vec<i64>,
}

/// The operations in the units lane's row.
pub fn operations(mem: &dyn Memory) -> Vec<Operation> {
    let Some(row) = mem.get(OPERATION_ROW) else {
        return Vec::new();
    };
    row["ops"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| Operation {
            id: o["op"].as_str().unwrap_or("").to_string(),
            objective: o["objective"].as_i64(),
            enemies: strs(&o["enemies"]),
            border: ints(&o["border"]),
            deadline: o["deadline"].as_i64(),
            main_axis: ints(&o["main_axis"]),
        })
        .collect()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

fn ints(v: &Value) -> Vec<i64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

/// The wings and own bases of an air body (`own`: the own states; empty = every base listed).
pub fn wings_of(air: &Value) -> Vec<Wing> {
    air["wings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let kind = w["aircraft_type"].as_str().unwrap_or("");
            Wing {
                name: w["wing"].as_str().unwrap_or("").to_string(),
                kind: kind.to_string(),
                role: crate::plan_run::war_mission(kind),
                planes: w["aircraft"].as_i64().unwrap_or(0),
                base_id: w["air_base"]["base_id"].as_i64().unwrap_or(0),
                base_state: w["air_base"]["state_id"].as_i64().unwrap_or(0),
                range_km: w["air_range_km"].as_f64().unwrap_or(0.0),
                region: w["region"]["id"].as_i64().filter(|r| *r > 0),
                missions: strs(&w["missions"]),
                standing_by: w["standing_by"].as_bool().unwrap_or(false),
                attached: !w["attached_army"].is_null(),
                transferring: w["transfer_to_base_id"].as_i64().is_some_and(|b| b > 0),
            }
        })
        .filter(|w| !w.name.is_empty())
        .collect()
}

pub fn bases_of(air: &Value, own: &BTreeSet<i64>) -> Vec<Base> {
    air["air_bases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let state = b["state_id"].as_i64()?;
            let full_km = b["reach_full_km"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| Some((r["region_id"].as_i64()?, r["range_for_full_km"].as_f64()?)))
                .collect();
            (own.is_empty() || own.contains(&state)).then(|| Base {
                state,
                free: b["free"].as_i64().unwrap_or(0),
                full_km,
            })
        })
        .collect()
}

/// The map facts in a hoi4_states body.
pub fn geo_of(body: &Value) -> BTreeMap<i64, Geo> {
    body["states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some((
                s["state_id"].as_i64()?,
                Geo {
                    x: s["x"].as_f64()?,
                    z: s["z"].as_f64()?,
                    region: s["region"].as_i64(),
                    owner: s["owner"].as_str().unwrap_or("").to_string(),
                    controller: s["controller"].as_str().unwrap_or("").to_string(),
                },
            ))
        })
        .collect()
}

/// Our share of the air power per region (hoi4_air_regions `air_superiority`, rows shown only).
pub fn superiority_of(body: &Value) -> BTreeMap<i64, f64> {
    body["air_superiority"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["shown"] == json!(true))
        .filter_map(|r| Some((r["region_id"].as_i64()?, r["superiority_pct"].as_f64()?)))
        .collect()
}

/// Our and the enemy's air power per region (hoi4_air_regions `our_air_power`, `enemy_air_power`,
/// rows shown only): the superiority read the day row records per fought region.
pub fn powers_of(body: &Value) -> BTreeMap<i64, (f64, f64)> {
    body["air_superiority"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["shown"] == json!(true))
        .filter_map(|r| {
            Some((
                r["region_id"].as_i64()?,
                (r["our_air_power"].as_f64()?, r["enemy_air_power"].as_f64()?),
            ))
        })
        .collect()
}

/// Our engaged divisions per state in the battles we attack (hoi4_battles `list[]`: state,
/// our_side, the attacker's engaged).
pub fn attacks_of(battles: &Value) -> BTreeMap<i64, usize> {
    let mut out: BTreeMap<i64, usize> = BTreeMap::new();
    for b in battles["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["our_side"] == json!("attacker"))
    {
        if let Some(st) = b["state"].as_i64() {
            *out.entry(st).or_default() +=
                b["attacker"]["engaged"].as_u64().unwrap_or(1).max(1) as usize;
        }
    }
    out
}

/// The close air support planes the game lets into the battles we attack, per state (hoi4_battles
/// `list[]`: state, `our_side`, `attacker.cas_planes_max`); a battle without the field adds nothing.
pub fn cas_caps_of(battles: &Value) -> BTreeMap<i64, i64> {
    let mut out: BTreeMap<i64, i64> = BTreeMap::new();
    for b in battles["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["our_side"] == json!("attacker"))
    {
        if let (Some(st), Some(cap)) = (
            b["state"].as_i64(),
            b["attacker"]["cas_planes_max"].as_f64(),
        ) {
            *out.entry(st).or_default() += cap.max(0.0).round() as i64;
        }
    }
    out
}

/// Each axis region's close support cap: the caps of the states in it (by the state's read region,
/// -state when not read); a region with no attack battle read keeps None.
pub fn cap_regions(axis: &mut [AxisRegion], caps: &BTreeMap<i64, i64>, geo: &BTreeMap<i64, Geo>) {
    for (st, cap) in caps {
        let region = geo.get(st).and_then(|g| g.region).unwrap_or(-st);
        if let Some(a) = axis.iter_mut().find(|a| a.region == region) {
            *a.cas_cap.get_or_insert(0) += cap;
        }
    }
}

/// THE MAIN EFFORT OF THE GROUND ATTACK (marks one axis region, returns how it was found): the
/// region of the first state of the first operation's `main_axis` that lies on the axis; else, at
/// war, the region where the most of our divisions attack (the nearer the first operation's
/// objective on a tie: the axis order); else the first operation's contact nearest its objective
/// (the axis's first region). Close support goes there first, up to what its battles take.
pub fn mark_main(
    axis: &mut [AxisRegion],
    ops: &[Operation],
    geo: &BTreeMap<i64, Geo>,
) -> &'static str {
    for a in axis.iter_mut() {
        a.main = false;
    }
    let region_of = |st: &i64| geo.get(st).and_then(|g| g.region).unwrap_or(-st);
    let named = ops
        .iter()
        .flat_map(|o| o.main_axis.iter())
        .find_map(|st| axis.iter().position(|a| a.region == region_of(st)));
    let (i, how) = match named {
        Some(i) => (Some(i), "operation main_axis"),
        None => match axis
            .iter()
            .enumerate()
            .filter(|(_, a)| a.fight > 0)
            .max_by(|(i, a), (j, b)| a.fight.cmp(&b.fight).then(j.cmp(i)))
        {
            Some((i, _)) => (Some(i), "the most of our divisions attacking"),
            None => (
                if axis.is_empty() { None } else { Some(0) },
                "the first operation's contact nearest its objective",
            ),
        },
    };
    if let Some(i) = i {
        axis[i].main = true;
    }
    how
}

/// THE VALUE OF A REGION IS WHERE OUR ATTACKS FIGHT: each axis region takes the divisions we
/// attack with in it (per state, `attacks`, by the state's read region, -state when not read); a
/// region our attacks fight in that no operation's border reaches (a beachhead, a second front)
/// joins the axis after the others, named by its state with the most of them. A live 1939 war
/// bed: 21 of 22 attacking divisions fought in one of the axis regions while the wings were spread
/// by contact states alone.
pub fn weigh(
    axis: &mut Vec<AxisRegion>,
    attacks: &BTreeMap<i64, usize>,
    geo: &BTreeMap<i64, Geo>,
    sup: &BTreeMap<i64, f64>,
) {
    let mut by_region: BTreeMap<i64, (usize, i64, usize)> = BTreeMap::new();
    for (st, n) in attacks {
        let region = geo.get(st).and_then(|g| g.region).unwrap_or(-st);
        let e = by_region.entry(region).or_insert((0, *st, 0));
        e.0 += n;
        if *n > e.2 {
            (e.1, e.2) = (*st, *n);
        }
    }
    for (region, (n, st, _)) in by_region {
        match axis.iter_mut().find(|a| a.region == region) {
            Some(a) => a.fight = n,
            None => axis.push(AxisRegion {
                region,
                target: st,
                contact: 0,
                our_pct: sup.get(&region).copied(),
                fight: n,
                ..Default::default()
            }),
        }
    }
}

/// The enemies an operation fights: its row's, else the owner of its objective.
fn enemies_of(op: &Operation, geo: &BTreeMap<i64, Geo>) -> Vec<String> {
    if !op.enemies.is_empty() {
        return op.enemies.clone();
    }
    op.objective
        .and_then(|o| geo.get(&o))
        .map(|g| {
            if g.controller.is_empty() {
                g.owner.clone()
            } else {
                g.controller.clone()
            }
        })
        .filter(|t| !t.is_empty())
        .into_iter()
        .collect()
}

fn dist(a: &Geo, b: &Geo) -> f64 {
    ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

/// The axis: per operation (in the units lane's order) the enemy states in contact with its
/// border, the nearest its objective first, grouped by region; at war with no operation, every
/// hostile land border. `sup`: our share per region.
pub fn axis(
    wars: &Value,
    ops: &[Operation],
    geo: &BTreeMap<i64, Geo>,
    sup: &BTreeMap<i64, f64>,
) -> Vec<AxisRegion> {
    let borders: Vec<&Value> = wars["borders"].as_array().into_iter().flatten().collect();
    let no_land: Vec<String> = strs(&wars["wars"]["no_land_front"]);
    let mut groups: Vec<(Vec<i64>, Option<i64>, bool)> = Vec::new();
    for op in ops {
        let enemies = enemies_of(op, geo);
        let mut contact: Vec<i64> = borders
            .iter()
            .filter(|b| {
                let tag = b["neighbour_tag"].as_str().unwrap_or("");
                enemies.iter().any(|e| e == tag)
                    || (enemies.is_empty()
                        && op
                            .objective
                            .is_some_and(|o| ints(&b["neighbour_states"]).contains(&o)))
            })
            .filter(|b| {
                op.border.is_empty()
                    || ints(&b["own_border_states"])
                        .iter()
                        .any(|s| op.border.contains(s))
            })
            .flat_map(|b| ints(&b["neighbour_states"]))
            .collect();
        contact.sort_unstable();
        contact.dedup();
        groups.push((contact, op.objective, true));
    }
    // a war no operation fights (a new war beside the standing front): its land contact follows
    // the operations' axis, so its region is covered and never left to the enemy
    if !groups.iter().all(|g| g.0.is_empty()) && wars["wars"]["at_war"] == json!(true) {
        let fought: Vec<String> = ops.iter().flat_map(|o| enemies_of(o, geo)).collect();
        let war: Vec<String> = strs(&wars["wars"]["enemies"]);
        let mut contact: Vec<i64> = borders
            .iter()
            .filter(|b| b["hostile"] == json!(true))
            .filter_map(|b| b["neighbour_tag"].as_str().map(|t| (t, b)))
            .filter(|(t, _)| {
                war.iter().any(|e| e == t)
                    && !fought.iter().any(|e| e == t)
                    && !no_land.iter().any(|e| e == t)
            })
            .flat_map(|(_, b)| ints(&b["neighbour_states"]))
            .collect();
        contact.sort_unstable();
        contact.dedup();
        if !contact.is_empty() {
            groups.push((contact, None, false));
        }
    }
    if groups.iter().all(|g| g.0.is_empty()) && wars["wars"]["at_war"] == json!(true) {
        let mut contact: Vec<i64> = borders
            .iter()
            .filter(|b| b["hostile"] == json!(true))
            .filter(|b| {
                !no_land
                    .iter()
                    .any(|t| Some(t.as_str()) == b["neighbour_tag"].as_str())
            })
            .flat_map(|b| ints(&b["neighbour_states"]))
            .collect();
        contact.sort_unstable();
        contact.dedup();
        groups = vec![(contact, None, false)];
    }
    let mut out: Vec<AxisRegion> = Vec::new();
    for (mut contact, objective, due) in groups {
        let goal = objective.and_then(|o| geo.get(&o));
        let d = |s: &i64| goal.zip(geo.get(s)).map_or(f64::MAX, |(g, x)| dist(g, x));
        contact.sort_by(|a, b| d(a).total_cmp(&d(b)).then(a.cmp(b)));
        for s in &contact {
            let region = geo.get(s).and_then(|g| g.region).unwrap_or(-s);
            if let Some(r) = out.iter_mut().find(|r| r.region == region) {
                r.contact += 1;
                r.due |= due;
            } else {
                out.push(AxisRegion {
                    region,
                    target: *s,
                    contact: 1,
                    our_pct: sup.get(&region).copied(),
                    due,
                    ..Default::default()
                });
            }
        }
    }
    out
}

/// One order the planner wants.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub tool: &'static str,
    pub mission: Option<&'static str>,
    /// the state named (the mission's target, the rebase's base)
    pub state: Option<i64>,
    pub region: Option<i64>,
    pub wings: Vec<String>,
    pub why: String,
}

/// What the planner decided: orders, fault rows, counts.
#[derive(Debug, Default)]
pub struct Planned {
    pub wants: Vec<Want>,
    pub faults: Vec<Value>,
    /// decision rows with their inputs (the close support row, `cas_on_attack`)
    pub records: Vec<Value>,
    /// (wing, plan row id) the rows hold this decision
    pub bound: Vec<(String, String)>,
    /// plan rows that gave planes to the attacks this hour (row, planes, why)
    pub yielded: Vec<Value>,
    /// the wings sent over a region of our attacks this hour (verified on a later read)
    pub front: Vec<FrontMove>,
    /// what the spare fighters' choice could not read (UNKNOWN: counted against a move there)
    pub unknown: Vec<Value>,
}

/// A wing the planner sends over a region where our attack executes or is due: a spare fighter,
/// or close support. A mission is verified on a later read (the wing over the region); a rebase
/// is the move's cost (the wing is away while it transfers).
#[derive(Clone, Debug, PartialEq)]
pub struct FrontMove {
    pub wing: String,
    pub role: &'static str,
    /// the region it flew over (None: standing by)
    pub from: Option<i64>,
    pub region: i64,
    pub planes: i64,
    pub rebase: bool,
    pub spare: bool,
}

/// What the attacks' regions lack (pure): the regions that take spare fighters, in order (those
/// our attacks fight in under the hold share; with none, those where an attack is due and the
/// enemy holds the air), each with the fighter planes that bring it to the hold share (by both
/// sides' power read over it and our planes per unit of power over the axis, minus what flies
/// there now). `executing`: the receivers are regions our attacks fight in (any held region
/// gives); else only quiet held regions give. A receiver whose power or planes per power is not
/// read is UNKNOWN: named, and no spare fighter goes to it.
#[derive(Debug, Default)]
pub struct FrontNeed {
    pub receivers: Vec<usize>,
    pub deficit: BTreeMap<usize, i64>,
    pub executing: bool,
    pub unknown: Vec<Value>,
}

pub fn front_need(s: &Situation, wings: &[Wing]) -> FrontNeed {
    let mut out = FrontNeed::default();
    let fought: Vec<usize> = (0..s.axis.len())
        .filter(|i| s.axis[*i].short(s.hold_share))
        .collect();
    out.executing = !fought.is_empty();
    out.receivers = if out.executing {
        fought
    } else {
        (0..s.axis.len())
            .filter(|i| s.axis[*i].due_short())
            .collect()
    };
    if out.receivers.is_empty() {
        return out;
    }
    let land = land_of(s.axis, wings, s.hold_share);
    for i in out.receivers.clone() {
        let a = &s.axis[i];
        match (a.power, land.per_power) {
            (Some((our, enemy)), Some(k)) => {
                let want = land.planes_for(enemy).unwrap_or(0);
                out.deficit
                    .insert(i, (want - (our.max(0.0) * k).ceil() as i64).max(0));
            }
            (power, k) => {
                out.unknown
                    .push(json!({"region": a.region, "fight": a.fight, "due": a.due,
                "power": if power.is_some() { json!("read") } else { json!("UNKNOWN") },
                "planes_per_power": k.map_or(json!("UNKNOWN"), |k| json!(k)),
                "counts": "against: no spare fighter goes to it while its need is not read"}))
            }
        }
    }
    out
}

/// The planner's inputs beyond the picture's wings and bases.
pub struct Situation<'a> {
    pub phase: Phase,
    pub axis: &'a [AxisRegion],
    pub geo: &'a BTreeMap<i64, Geo>,
    /// km per map unit (the air read's), for the range estimate
    pub km_per_unit: Option<f64>,
    /// wings with an order not judged yet
    pub pending: &'a BTreeSet<String>,
    /// (wing, region, base id) the game refused
    pub refused: &'a BTreeSet<(String, i64, i64)>,
    /// (wing, base state) rebases the game refused
    pub base_refused: &'a BTreeSet<(String, i64)>,
    /// whether the fuel lets wings train
    pub fuel_ok: bool,
    /// the plan's air rows whose condition holds, in the plan's order
    pub rows: &'a [PlanRow],
    /// `air.hold_share` ([`hold_share`])
    pub hold_share: f64,
    /// per wing, the plan row the lane's last order gave it (a wing on its way to a row counts for
    /// it, and a wing flying a row stays with it: no back and forth between two rows)
    pub bound: &'a BTreeMap<String, String>,
}

/// Whether `w` reaches the region of axis row `r` from base state `base`: certain when the air
/// read's full-cover range from that base is within the wing's range; else by the lane's estimate
/// (the centres' distance against the wing's range; unknown geometry: the game answers).
fn reaches(
    s: &Situation,
    full: &BTreeMap<i64, &BTreeMap<i64, f64>>,
    w: &Wing,
    base: i64,
    r: &AxisRegion,
) -> bool {
    if full
        .get(&base)
        .and_then(|m| m.get(&r.region))
        .is_some_and(|km| *km <= w.range_km)
    {
        return true;
    }
    let (Some(k), Some(a), Some(b)) = (s.km_per_unit, s.geo.get(&base), s.geo.get(&r.target))
    else {
        return true;
    };
    w.range_km <= 0.0 || dist(a, b) * k <= w.range_km
}

fn km(s: &Situation, a: i64, b: i64) -> f64 {
    match (s.km_per_unit, s.geo.get(&a), s.geo.get(&b)) {
        (Some(k), Some(x), Some(y)) => dist(x, y) * k,
        _ => f64::MAX,
    }
}

/// One air row of the plan (`air_plan`) whose condition holds: a mission over a region (a sea
/// region too: an invasion's crossing), with the planes it asks and the base it names.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRow {
    pub id: String,
    pub mission: &'static str,
    pub region: i64,
    pub base_state: Option<i64>,
    /// the airframe family it asks for (None: any wing whose role flies the mission)
    pub airframe: Option<String>,
    pub planes: i64,
    /// a state in or by its region (a landing's target): the range estimate where no base read
    /// gives the region's full-cover range
    pub near: Option<i64>,
}

const MISSIONS: [&str; 14] = [
    "air_superiority",
    "cas",
    "interception",
    "strategic_bombing",
    "naval_strike",
    "kamikaze",
    "port_strike",
    "logistics_strike",
    "air_supply",
    "training",
    "naval_mines",
    "naval_minesweeping",
    "recon",
    "naval_patrol",
];

/// An airframe without its generation (`small_plane_airframe_1` -> `small_plane_airframe`).
fn family(kind: &str) -> &str {
    kind.rsplit_once('_')
        .filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit()))
        .map_or(kind, |(f, _)| f)
}

/// The truth of a plan condition over the picture (wars, the states read, the date); None when
/// an atom is not in the picture.
pub fn when_holds(
    v: &Value,
    wars: &Value,
    geo: &BTreeMap<i64, Geo>,
    player: &str,
    now: GameHour,
) -> Option<bool> {
    let all = |parts: &Vec<Value>, any: bool| {
        let t: Vec<Option<bool>> = parts
            .iter()
            .map(|p| when_holds(p, wars, geo, player, now))
            .collect();
        if t.contains(&Some(any)) {
            Some(any)
        } else if t.iter().all(|x| *x == Some(!any)) {
            Some(!any)
        } else {
            None
        }
    };
    match v {
        Value::Null => Some(true),
        Value::Array(a) => all(a, false),
        Value::Object(m) if m.len() == 1 => match m.iter().next() {
            Some((k, Value::Array(a))) if k == "all" => all(a, false),
            Some((k, Value::Array(a))) if k == "any" => all(a, true),
            Some((k, x)) if k == "not" => when_holds(x, wars, geo, player, now).map(|b| !b),
            _ => None,
        },
        Value::String(t) => {
            let t = t.trim();
            let listed =
                |field: &str, tag: &str| strs(&wars["wars"][field]).iter().any(|e| e == tag);
            if let Some(d) = t.strip_prefix("date") {
                let d = d.trim();
                let (op, rest) = ["<=", ">=", "<", ">", ":"]
                    .iter()
                    .find_map(|o| d.strip_prefix(o).map(|r| (*o, r.trim())))?;
                let at = crate::plan_predicate::date_hour(rest)?;
                return Some(match op {
                    "<" => now < at,
                    "<=" => now <= at,
                    ">" => now > at,
                    _ => now >= at,
                });
            }
            let (atom, arg) = t.split_once(':')?;
            match atom {
                "at_war_with" => Some(listed("enemies", arg)),
                "not_at_war" => Some(!listed("enemies", arg)),
                "capitulated" => Some(listed("capitulated", arg)),
                "controls_state" => geo.get(&arg.parse().ok()?).map(|g| g.controller == player),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The plan's air rows whose condition holds (`when` true, `until` not), each over its region or,
/// once `switch_when` holds, over `then_region`; and the rows whose condition the picture cannot
/// tell, with the condition (a record, never a guess).
pub fn plan_rows(
    plan: &Value,
    wars: &Value,
    geo: &BTreeMap<i64, Geo>,
    player: &str,
    now: GameHour,
) -> (Vec<PlanRow>, Vec<(String, Value)>) {
    let (mut on, mut unread) = (Vec::new(), Vec::new());
    for r in plan["air_plan"].as_array().into_iter().flatten() {
        let (Some(id), Some(mission), Some(mut region)) = (
            r["id"].as_str(),
            r["mission"]
                .as_str()
                .and_then(|m| MISSIONS.iter().find(|x| **x == m)),
            r["region"].as_i64(),
        ) else {
            continue;
        };
        let until = if r["until"].is_null() {
            Some(false)
        } else {
            when_holds(&r["until"], wars, geo, player, now)
        };
        match (when_holds(&r["when"], wars, geo, player, now), until) {
            (Some(true), Some(false)) => {}
            (Some(false), _) | (_, Some(true)) => continue,
            _ => {
                unread.push((
                    id.to_string(),
                    json!({"when": r["when"], "until": r["until"]}),
                ));
                continue;
            }
        }
        if !r["switch_when"].is_null()
            && when_holds(&r["switch_when"], wars, geo, player, now) == Some(true)
        {
            region = r["then_region"].as_i64().unwrap_or(region);
        }
        on.push(PlanRow {
            id: id.to_string(),
            mission,
            region,
            base_state: r["base_state"].as_i64(),
            airframe: r["airframe"].as_str().map(|a| family(a).to_string()),
            planes: r["count"].as_i64().unwrap_or(0),
            near: None,
        });
    }
    (on, unread)
}

/// THE AIR A SEA LANDING NEEDS, FROM ITS PLAN ROW: a landing (`invasions[]` with `air_regions`)
/// whose `when` is not shown false and whose target the player does not control yet, at war with the target's
/// controller, takes fighters over each of its air regions before it executes; once the target is
/// ours, while the war with its owner goes on, the fighters stay and close support flies over the
/// target's region and those of its landing states (the beachhead's battles). Planes: `share` of
/// the fighters (and of the close support) per landing, split over its regions. No base is named:
/// a wing out of range moves by the read reach (see `plan_wings`). Returns the rows and the
/// target states not read yet (read by id, the landing waits on them).
pub fn invasion_rows(
    plan: &Value,
    wars: &Value,
    geo: &BTreeMap<i64, Geo>,
    player: &str,
    now: GameHour,
    planes: (i64, i64),
    share: f64,
) -> (Vec<PlanRow>, Vec<i64>) {
    let (mut out, mut unread) = (Vec::new(), Vec::new());
    let enemies = strs(&wars["wars"]["enemies"]);
    for r in plan["invasions"].as_array().into_iter().flatten() {
        let regions = ints(&r["air_regions"]);
        let (Some(id), Some(target)) = (r["id"].as_str(), r["target_state"].as_i64()) else {
            continue;
        };
        if regions.is_empty() {
            continue;
        }
        let Some(g) = geo.get(&target) else {
            unread.push(target);
            continue;
        };
        let landed = g.controller == player;
        let at_war = enemies
            .iter()
            .any(|e| e == if landed { &g.owner } else { &g.controller });
        // a condition the picture cannot tell (a focus, a wargoal) does not hold the cover back:
        // at war with the target's holder the landing zone's air is taken ahead of the landing
        if !at_war || (!landed && when_holds(&r["when"], wars, geo, player, now) == Some(false)) {
            continue;
        }
        let row = |mission: &'static str, region: i64, total: i64, n: usize| PlanRow {
            id: format!("{INVASION_ROW}{id}"),
            mission,
            region,
            base_state: None,
            airframe: None,
            planes: ((total as f64 * share) / n.max(1) as f64).ceil() as i64,
            near: Some(target),
        };
        out.extend(
            regions
                .iter()
                .map(|reg| row("air_superiority", *reg, planes.0, regions.len())),
        );
        if landed {
            let mut beach: Vec<i64> = std::iter::once(target)
                .chain(ints(&r["landing_states"]))
                .filter_map(|st| geo.get(&st).and_then(|g| g.region))
                .collect();
            beach.dedup();
            let n = beach.len();
            out.extend(beach.into_iter().map(|reg| row("cas", reg, planes.1, n)));
        }
    }
    // two rows of one landing zone (a landing and its retry): its air once
    let mut seen = BTreeSet::new();
    out.retain(|r| seen.insert((r.mission, r.region)));
    (out, unread)
}

/// The states a condition names (`controls_state:N`).
fn named_states(v: &Value) -> Vec<i64> {
    match v {
        Value::String(t) => t
            .trim()
            .strip_prefix("controls_state:")
            .and_then(|n| n.trim().parse().ok())
            .into_iter()
            .collect(),
        Value::Array(a) => a.iter().flat_map(named_states).collect(),
        Value::Object(m) => m.values().flat_map(named_states).collect(),
        _ => Vec::new(),
    }
}

/// Whether a wing flies the mission of a row: its airframe family when the row names one, else
/// a role that flies that mission (fighters cover and intercept, naval bombers strike at sea).
fn fits(w: &Wing, row: &PlanRow) -> bool {
    match &row.airframe {
        Some(f) => family(&w.kind) == f,
        None => match row.mission {
            "air_superiority" | "interception" => w.role == Some("air_superiority"),
            "naval_mines" | "naval_patrol" => w.kind.contains("naval_bomber"),
            "naval_strike" | "port_strike" | "strategic_bombing" => sea::flies(w, row.mission),
            "air_supply" => w.kind.contains("transport"),
            m => w.role == Some(m),
        },
    }
}

/// The decision for every wing (pure): see the module text.
pub fn plan_wings(s: &Situation, wings: &[Wing], bases: &[Base]) -> Planned {
    let mut out = Planned::default();
    let open = |w: &Wing| !w.attached && !w.transferring && !s.pending.contains(&w.name);
    let full: BTreeMap<i64, &BTreeMap<i64, f64>> =
        bases.iter().map(|b| (b.state, &b.full_km)).collect();
    let mut room: BTreeMap<i64, i64> = bases.iter().map(|b| (b.state, b.free)).collect();
    // the plan's rows first, each up to the planes it asks (the researched plan's number): the
    // wings already flying it, then those at its base, then the rest; a wing short of the
    // region's read full-cover range, or refused over it, moves to the row's base
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut row_missions: BTreeMap<(&'static str, i64), (String, Vec<String>)> = BTreeMap::new();
    let mut row_rebases: BTreeMap<i64, (String, Vec<String>)> = BTreeMap::new();
    // THE ATTACKS' AIR COMES BEFORE THE ROWS' REGIONS: while our attacks fight under the hold
    // share somewhere, a row's fighters beyond what holds its own region are spare (the row asks
    // that many planes less), and a close-support row over an axis region no attack fights in
    // gives its wings to the attacks whose air is not lost. A live 1940 war bed: the plan's rows
    // held 1,000+ fighter power over a region at 92% while the attacked region sat at 0-23% for
    // the war's first week, and close support stayed over the unattacked region.
    let spare = spare_fighters(s, wings, &open);
    let need = front_need(s, wings);
    let mut deficit = need.deficit.clone();
    out.unknown = need.unknown.clone();
    let support_open = s.axis.iter().any(|a| a.fight > 0 && a.support_works());
    // a wing flying its role over a region our attacks fight in stays there unless it is spare:
    // no row over another region (a sea row, a quiet region's row) takes it (a live 1940 war bed:
    // the sea rows took the fighters while the attacked region's air fell from 62% to none)
    let guarded = |w: &Wing, row: &PlanRow| {
        w.region != Some(row.region)
            && !spare.contains(&w.name)
            && !w.standing_by
            && w.role.is_some_and(|r| w.missions.iter().any(|m| m == r))
            && s.axis
                .iter()
                .any(|a| a.fight > 0 && Some(a.region) == w.region)
    };
    let yields = |row: &PlanRow| {
        let row_fought = s.axis.iter().any(|a| a.region == row.region && a.fight > 0);
        row.mission == "cas" && support_open && !row_fought && !row.id.starts_with(INVASION_ROW)
    };
    let row_flies = |w: &Wing, row: &PlanRow| {
        w.region == Some(row.region) && w.missions.iter().any(|m| m == row.mission)
    };
    let row_ask = |row: &PlanRow| {
        let released: i64 = wings
            .iter()
            .filter(|w| spare.contains(&w.name) && row_flies(w, row))
            .map(|w| w.planes.max(1))
            .sum();
        (row.planes.max(1) - released).max(0)
    };
    // A WING STAYS WITH THE ROW IT FLIES (no back and forth): every row first keeps the wings
    // flying it and counts those on their way to it (the lane's last order bound them to it),
    // before any row takes another row's wing. A live 1940 war: two fighter rows over regions 38
    // and 39 swapped the same two wings between their bases every half game day for months, each
    // away while it transferred.
    let mut pre: Vec<i64> = vec![0; s.rows.len()];
    for (ri, row) in s.rows.iter().enumerate() {
        if yields(row) {
            continue;
        }
        let ask = row_ask(row);
        pre[ri] = wings
            .iter()
            .filter(|w| !open(w) && s.bound.get(&w.name) == Some(&row.id))
            .map(|w| w.planes.max(1))
            .sum();
        for w in wings.iter().filter(|w| {
            open(w)
                && !spare.contains(&w.name)
                && fits(w, row)
                && !guarded(w, row)
                && row_flies(w, row)
        }) {
            if pre[ri] >= ask {
                break;
            }
            if taken.insert(w.name.clone()) {
                pre[ri] += w.planes.max(1);
                out.bound.push((w.name.clone(), row.id.clone()));
            }
        }
    }
    for (ri, row) in s.rows.iter().enumerate() {
        // a close-support row over a region where no attack of ours fights (a landing's crossing
        // excepted: its fight comes with the landing) gives its wings to the attacks
        if yields(row) {
            out.yielded.push(json!({"row": row.id, "mission": row.mission, "region": row.region,
                "why": "close support over a region no attack of ours fights in, while our attacks fight under air not lost: its wings fly the attacks"}));
            continue;
        }
        let kept = wings
            .iter()
            .filter(|w| open(w) && fits(w, row) && guarded(w, row))
            .count();
        if kept > 0 {
            out.yielded.push(json!({"row": row.id, "mission": row.mission, "region": row.region, "kept_over_attacks": kept,
                "why": "wings flying over a region our attacks fight in are not taken by a row over another region"}));
        }
        let flies =
            |w: &Wing| w.region == Some(row.region) && w.missions.iter().any(|m| m == row.mission);
        let released: i64 = wings
            .iter()
            .filter(|w| spare.contains(&w.name) && flies(w))
            .map(|w| w.planes.max(1))
            .sum();
        if released > 0 {
            out.yielded.push(json!({"row": row.id, "mission": row.mission, "region": row.region, "planes": released,
                "why": "fighters beyond what holds the row's region at the hold share, while our attacks fight under it elsewhere"}));
        }
        let ask = (row.planes.max(1) - released).max(0);
        // the read full-cover range from a base, else the distance to the row's state
        let reach = |b: i64| {
            full.get(&b)
                .and_then(|m| m.get(&row.region))
                .copied()
                .or(row.near.map(|n| km(s, b, n)).filter(|k| *k < f64::MAX))
        };
        let mut cand: Vec<&Wing> = wings
            .iter()
            .filter(|w| {
                open(w)
                    && !taken.contains(&w.name)
                    && !spare.contains(&w.name)
                    && fits(w, row)
                    && !guarded(w, row)
            })
            .collect();
        // those flying it, those at its base, then the nearest
        cand.sort_by(|a, b| {
            let key = |w: &Wing| (!flies(w), Some(w.base_state) != row.base_state);
            let near = |w: &Wing| reach(w.base_state).unwrap_or(f64::MAX);
            key(a)
                .cmp(&key(b))
                .then(near(a).total_cmp(&near(b)))
                .then(a.name.cmp(&b.name))
        });
        let mut planes = pre[ri];
        let mut unreached = 0;
        for w in cand {
            if planes >= ask {
                break;
            }
            if flies(w) {
                planes += w.planes.max(1);
                taken.insert(w.name.clone());
                out.bound.push((w.name.clone(), row.id.clone()));
                continue;
            }
            // a row naming no base and no state near its region, with no read range from the
            // wing's base while the map's scale is read, is never flown blind (a live 1939 war
            // bed: sea rows flown from bases out of range, refused region_out_of_range one wing
            // at a time); a plan row naming a base or a state is the game's to answer
            let blind = row.base_state.is_none() && row.near.is_none() && s.km_per_unit.is_some();
            let short = reach(w.base_state).map_or(blind, |km| km > w.range_km);
            let refused = s.refused.contains(&(w.name.clone(), row.region, w.base_id));
            let free_base = |b: &i64| {
                *b != w.base_state
                    && room.get(b).is_some_and(|f| *f >= w.planes)
                    && !s.base_refused.contains(&(w.name.clone(), *b))
            };
            // the row's base; a row naming none: the own base with room whose read full-cover
            // range over the region is the shortest within the wing's range
            let base = match row.base_state {
                Some(b) => Some(b).filter(|b| (short || refused) && free_base(b)),
                None if short || refused => bases
                    .iter()
                    .filter(|b| free_base(&b.state))
                    .filter_map(|b| {
                        reach(b.state)
                            .filter(|km| *km <= w.range_km)
                            .map(|km| (km, b.state))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                    .map(|(_, st)| st),
                None => None,
            };
            // a row naming no base takes no wing that no base with room brings in range: it
            // flies the front instead
            // a wing refused over the row's region that no base with room brings back in range is
            // left to the front, never held by a row it cannot fly (it stood idle: a live 1939
            // war bed, 53 such rows)
            if base.is_none() && (row.base_state.is_none() || refused) && (short || refused) {
                unreached += 1;
                continue;
            }
            planes += w.planes.max(1);
            taken.insert(w.name.clone());
            out.bound.push((w.name.clone(), row.id.clone()));
            match base {
                Some(b) => {
                    *room.entry(b).or_default() -= w.planes;
                    row_rebases
                        .entry(b)
                        .or_insert_with(|| (row.id.clone(), Vec::new()))
                        .1
                        .push(w.name.clone());
                }
                None => row_missions
                    .entry((row.mission, row.region))
                    .or_insert_with(|| (row.id.clone(), Vec::new()))
                    .1
                    .push(w.name.clone()),
            }
        }
        if unreached > 0 && planes == 0 {
            // the row is unflown (its wings fly the front): a row fault, not an idle wing
            out.faults.push(json!({"row": row.id, "reason": format!(
                "{} over region {}: none of {unreached} wings reaches it from a usable base with room (by the read reach, else the distance to state {:?})",
                row.mission, row.region, row.near)}));
        }
    }
    for ((mission, region), (id, names)) in row_missions {
        for chunk in names.chunks(BATCH) {
            out.wants.push(Want {
                tool: MISSION,
                mission: Some(mission),
                state: None,
                region: Some(region),
                wings: chunk.to_vec(),
                why: format!("plan row {id}: {mission} over region {region}"),
            });
        }
    }
    for (st, (id, names)) in row_rebases {
        for chunk in names.chunks(BATCH) {
            out.wants.push(Want {
                tool: REBASE,
                mission: None,
                state: Some(st),
                region: None,
                wings: chunk.to_vec(),
                why: format!("plan row {id}: to the base in state {st}, in range of its region"),
            });
        }
    }
    let free = |w: &Wing| open(w) && !taken.contains(&w.name);
    if s.phase == Phase::Peace {
        if s.fuel_ok {
            let mut by_base: BTreeMap<i64, Vec<String>> = BTreeMap::new();
            // a wing the game refused training from this base is not asked again from it
            for w in wings.iter().filter(|w| {
                free(w)
                    && w.standing_by
                    && !s.refused.contains(&(w.name.clone(), NO_REGION, w.base_id))
            }) {
                by_base
                    .entry(w.base_state)
                    .or_default()
                    .push(w.name.clone());
            }
            for (base, names) in by_base {
                for chunk in names.chunks(BATCH) {
                    out.wants.push(Want { tool: MISSION, mission: Some("training"), state: Some(base), region: None,
                        wings: chunk.to_vec(), why: "peace and no operation: standing-by wings train while the fuel covers an operation's deadline".into() });
                }
            }
        }
        return out;
    }
    if s.axis.is_empty() {
        for w in wings
            .iter()
            .filter(|w| free(w) && w.standing_by && w.role.is_some())
        {
            out.faults.push(json!({"wing": w.name, "reason": "no axis: no operation of the units lane, no hostile land border and no sea or air mission of value its kind flies"}));
        }
        return out;
    }
    let on_axis = |r: Option<i64>| r.and_then(|r| s.axis.iter().position(|a| a.region == r));
    // close support helps only where our attacks fight: once any axis region shows them, only those
    let fought_any = s.axis.iter().any(|a| a.fight > 0);
    let idle_support =
        |i: usize| !s.axis[i].support_works() || (fought_any && s.axis[i].fight == 0);
    // CLOSE SUPPORT FOLLOWS THE MAIN EFFORT, UP TO WHAT ITS BATTLES TAKE: the main region first
    // while close support can work there (we do not lose the air over it), each region up to the
    // planes the game lets into the battles we attack there (`cas_cap`; unread: no limit known)
    let main = s
        .axis
        .iter()
        .position(|a| a.main)
        .filter(|i| !idle_support(*i));
    let flying = |w: &Wing, role: &str| {
        !w.standing_by && !w.training() && w.missions.iter().any(|m| m == role)
    };
    let mut load: BTreeMap<(&str, usize), i64> = BTreeMap::new();
    // a region takes close support while the planes over it are below what its battles take
    let cas_room = |load: &BTreeMap<(&str, usize), i64>, i: usize| {
        s.axis[i]
            .cas_cap
            .is_none_or(|c| load.get(&("cas", i)).copied().unwrap_or(0) < c)
    };
    // the close support over the main region counts first (the strongest kept), then the rest
    let mut ordered: Vec<&Wing> = wings.iter().filter(|w| free(w)).collect();
    ordered.sort_by_key(|w| {
        (
            w.role != Some("cas") || on_axis(w.region) != main,
            std::cmp::Reverse(w.planes),
        )
    });
    // planes per axis region and role already flying there (kept: no churn)
    let mut todo: Vec<&Wing> = Vec::new();
    for w in ordered {
        let Some(role) = w.role else { continue };
        let flying = flying(w, role);
        match (flying, on_axis(w.region)) {
            // close support over a region the enemy holds is decided again (moved or held); a
            // spare fighter over a region we hold goes to a fought region the enemy holds; close
            // support past what its region's battles take, or off the main region while the main
            // region takes more, is decided again
            (true, Some(i))
                if !(role == "cas"
                    && (idle_support(i)
                        || !cas_room(&load, i)
                        || main.is_some_and(|m| m != i && cas_room(&load, m))))
                    && !spare.contains(&w.name) =>
            {
                *load.entry((role, i)).or_default() += w.planes.max(1);
            }
            _ => todo.push(w),
        }
    }
    // fighters first: the cover goes up before the support it covers; a spare fighter that
    // reaches a region short of air from its own base goes before one that must rebase (the
    // rebase is the move's cost: the wing is away while it transfers)
    let rebase_cost = |w: &Wing| {
        spare.contains(&w.name)
            && !need
                .receivers
                .iter()
                .any(|i| reaches(s, &full, w, w.base_state, &s.axis[*i]))
    };
    todo.sort_by_key(|w| {
        (
            w.role != Some("air_superiority"),
            rebase_cost(w),
            w.name.clone(),
        )
    });
    type MissionWings = (Option<i64>, Vec<String>);
    let mut missions: BTreeMap<(&'static str, i64), MissionWings> = BTreeMap::new();
    let mut rebases: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut holds: Vec<String> = Vec::new();
    for w in todo {
        let role = w.role.unwrap_or("air_superiority");
        // the regions it may fly over, in the order it should: fighters to a region the enemy
        // holds first, then the least covered by its weight; close support to held regions only
        // (all of them when none is held is no choice: it holds); bombers the main region
        let mut order: Vec<usize> = (0..s.axis.len()).collect();
        match role {
            "air_superiority" | "cas" => {
                // the planes over a region against its value: contact states and the divisions
                // our attacks fight with there (close support: the attacks alone)
                let value = |i: &usize| {
                    if role == "cas" && fought_any {
                        s.axis[*i].fight
                    } else {
                        s.axis[*i].contact + s.axis[*i].fight
                    }
                };
                let weight = |i: &usize| {
                    *load.get(&(role, *i)).unwrap_or(&0) as f64 / value(i).max(1) as f64
                };
                order.sort_by(|a, b| {
                    // fighters: the attacks under the hold share first, the main effort's before
                    // the others, then any region lost
                    let short =
                        |i: &usize| role == "air_superiority" && s.axis[*i].short(s.hold_share);
                    let main_short = |i: &usize| short(i) && s.axis[*i].main;
                    let lost = |i: &usize| role == "air_superiority" && s.axis[*i].lost();
                    short(b)
                        .cmp(&short(a))
                        .then(main_short(b).cmp(&main_short(a)))
                        .then(lost(b).cmp(&lost(a)))
                        .then(weight(a).total_cmp(&weight(b)))
                        .then(a.cmp(b))
                });
                // a spare fighter moves to a region short of air that still lacks planes, or stays
                if spare.contains(&w.name) {
                    order.retain(|i| deficit.get(i).is_some_and(|d| *d > 0));
                }
                if role == "cas" {
                    let held: Vec<usize> = order
                        .iter()
                        .copied()
                        .filter(|i| !idle_support(*i))
                        .collect();
                    if held.is_empty() {
                        if !w.standing_by {
                            holds.push(w.name.clone());
                        }
                        out.faults.push(json!({"wing": w.name, "reason": "close support held: over every axis region our attacks fight in the enemy holds the air and no fighter of ours contests it"}));
                        continue;
                    }
                    order = held;
                    // the main region, then the most attacked; a region its battles' cap fills
                    // comes after those with room (all full: the main region, the surplus)
                    order.sort_by_key(|i| {
                        (
                            !cas_room(&load, *i),
                            Some(*i) != main,
                            std::cmp::Reverse(s.axis[*i].fight),
                            *i,
                        )
                    });
                }
            }
            _ => {}
        }
        let reachable: Vec<usize> = order
            .iter()
            .copied()
            .filter(|i| {
                !s.refused
                    .contains(&(w.name.clone(), s.axis[*i].region, w.base_id))
                    && reaches(s, &full, w, w.base_state, &s.axis[*i])
            })
            .collect();
        let front = |i: usize| {
            (role == "air_superiority" && need.deficit.contains_key(&i))
                || (role == "cas" && s.axis[i].fight > 0)
        };
        if let Some(i) = reachable.first().copied() {
            let a = &s.axis[i];
            *load.entry((role, i)).or_default() += w.planes.max(1);
            if role == "air_superiority" {
                if let Some(d) = deficit.get_mut(&i) {
                    *d -= w.planes.max(1);
                }
            }
            // already flying it there (decided again and kept): no order
            if flying(w, role) && w.region == Some(a.region) {
                continue;
            }
            if front(i) && w.region != Some(a.region) {
                out.front.push(FrontMove {
                    wing: w.name.clone(),
                    role,
                    from: w.region,
                    region: a.region,
                    planes: w.planes.max(1),
                    rebase: false,
                    spare: spare.contains(&w.name),
                });
            }
            missions
                .entry((role, a.target))
                .or_insert_with(|| (Some(a.region), Vec::new()))
                .1
                .push(w.name.clone());
            continue;
        }
        // out of range (or refused) from its base: the own base nearest the first region in its
        // order that reaches it and has room
        // the first region in its order that an own base with room reaches (the nearest base to
        // it): a move only when that base is nearer than its own, or its own was refused
        let refused_here = s.refused.iter().any(|r| r.0 == w.name && r.2 == w.base_id);
        let pick = order.iter().find_map(|i| {
            let gi = *i;
            let goal = &s.axis[*i];
            room.iter()
                .filter(|(st, free)| {
                    **free >= w.planes
                        && **st != w.base_state
                        && !s.base_refused.contains(&(w.name.clone(), **st))
                })
                .filter(|(st, _)| reaches(s, &full, w, **st, goal))
                .min_by(|a, b| {
                    km(s, *a.0, goal.target)
                        .total_cmp(&km(s, *b.0, goal.target))
                        .then(a.0.cmp(b.0))
                })
                .map(|(st, _)| *st)
                .filter(|st| {
                    refused_here || km(s, *st, goal.target) < km(s, w.base_state, goal.target)
                })
                .map(|st| (st, gi))
        });
        if let Some((st, i)) = pick {
            *room.entry(st).or_default() -= w.planes;
            if role == "air_superiority" {
                if let Some(d) = deficit.get_mut(&i) {
                    *d -= w.planes.max(1);
                }
            }
            if front(i) {
                out.front.push(FrontMove {
                    wing: w.name.clone(),
                    role,
                    from: w.region,
                    region: s.axis[i].region,
                    planes: w.planes.max(1),
                    rebase: true,
                    spare: spare.contains(&w.name),
                });
            }
            rebases.entry(st).or_default().push(w.name.clone());
        } else if spare.contains(&w.name) || order.is_empty() {
            // a spare fighter no base brings over the region it was spare for keeps its own
            continue;
        } else {
            // standing by, or flying where it does nothing (close support with no attack under
            // it): named with its reason, never left silent
            let goal = &s.axis[order[0]];
            let now = if w.standing_by || w.training() {
                ""
            } else {
                " (it keeps its mission meanwhile)"
            };
            out.faults.push(json!({"wing": w.name, "reason": format!(
                "no own air base with room for its {} planes within its {} km of any axis region (the first: region {}, state {}){now}",
                w.planes, w.range_km, goal.region, goal.target)}));
        }
    }
    for ((role, target), (region, names)) in missions {
        for chunk in names.chunks(BATCH) {
            out.wants.push(Want {
                tool: MISSION,
                mission: Some(role),
                state: Some(target),
                region,
                wings: chunk.to_vec(),
                why: format!(
                    "{role} over the axis region {} (contact state {target})",
                    region.unwrap_or(-target)
                ),
            });
        }
    }
    for (st, names) in rebases {
        for chunk in names.chunks(BATCH) {
            out.wants.push(Want { tool: REBASE, mission: None, state: Some(st), region: None, wings: chunk.to_vec(),
                why: format!("to the own air base in state {st}: the nearest the axis within the wings' range, with room") });
        }
    }
    for name in holds {
        out.wants.push(Want { tool: HOLD, mission: None, state: None, region: None, wings: vec![name],
            why: "close support withdrawn: the enemy holds the air over every attacked axis region and no fighter of ours contests it".into() });
    }
    let cas_total: i64 = wings
        .iter()
        .filter(|w| !w.attached && w.role == Some("cas"))
        .map(|w| w.planes.max(1))
        .sum();
    if cas_total > 0 {
        let mut row = cas_row(s, &load, cas_total);
        let (zones, signal) = air_zones(s, wings, &out.wants);
        row["zones"] = zones;
        row["signal"] = signal;
        out.records.push(row);
    }
    out
}

/// THE AIR OVER EACH ZONE OF OUR ATTACKS, AFTER THIS DECISION (the daily row a later audit
/// counts): per axis region our attacking divisions, the battles' close support cap, our and the
/// enemy's read power and share, and the planes over it by mission (a wing ordered there now
/// counts there; one ordered to rebase counts nowhere: it is away while it transfers). The signal
/// names each attacked region, the main effort first, that fights without close support or under
/// the enemy's air, with this same decision's answer there (the planes sent) or UNANSWERED.
pub fn air_zones(s: &Situation, wings: &[Wing], wants: &[Want]) -> (Value, Value) {
    let mut sent: BTreeMap<&str, (&str, i64)> = BTreeMap::new();
    let mut moving: BTreeSet<&str> = BTreeSet::new();
    for w in wants {
        for n in &w.wings {
            match (w.tool, w.mission, w.region) {
                (MISSION, Some(m), Some(r)) => {
                    sent.insert(n.as_str(), (m, r));
                }
                (t, _, _) if t == REBASE || t == HOLD => {
                    moving.insert(n.as_str());
                }
                _ => {}
            }
        }
    }
    let mut over: BTreeMap<i64, BTreeMap<String, i64>> = BTreeMap::new();
    let mut new_over: BTreeMap<i64, BTreeMap<String, i64>> = BTreeMap::new();
    for w in wings.iter().filter(|w| !moving.contains(w.name.as_str())) {
        let at = match sent.get(w.name.as_str()) {
            Some((m, r)) => {
                *new_over
                    .entry(*r)
                    .or_default()
                    .entry(m.to_string())
                    .or_default() += w.planes.max(1);
                Some((m.to_string(), *r))
            }
            None if !w.standing_by && !w.training() => w
                .region
                .zip(w.missions.first().cloned())
                .map(|(r, m)| (m, r)),
            None => None,
        };
        if let Some((m, r)) = at {
            *over.entry(r).or_default().entry(m).or_default() += w.planes.max(1);
        }
    }
    let mut order: Vec<&AxisRegion> = s.axis.iter().filter(|a| a.fight > 0).collect();
    order.sort_by_key(|a| (!a.main, std::cmp::Reverse(a.fight), a.region));
    let mut signal = Vec::new();
    for a in &order {
        let by = over.get(&a.region);
        let cas = by.and_then(|m| m.get("cas")).copied().unwrap_or(0);
        let mut why = Vec::new();
        if cas == 0 {
            why.push("no close support over its battles");
        }
        if a.lost() {
            why.push("the enemy holds the air");
        }
        if a.our_pct.is_none() {
            why.push("its air share is UNKNOWN (counted against it)");
        }
        if why.is_empty() {
            continue;
        }
        let answer = new_over.get(&a.region).map_or(json!("UNANSWERED: no wing of ours reaches it from a base with room, or every one is spoken for"), |m| json!(m));
        signal.push(json!({"region": a.region, "main": a.main, "fight": a.fight, "why": why, "answer": answer}));
    }
    let zones: Vec<Value> = s
        .axis
        .iter()
        .filter(|a| a.fight > 0 || a.main || a.due)
        .map(|a| {
            json!({"region": a.region, "main": a.main, "fight": a.fight, "due": a.due, "cas_cap": a.cas_cap,
                "our_pct": a.our_pct.map_or(json!("UNKNOWN"), |p| json!(p)),
                "power": a.power.map_or(json!("UNKNOWN"), |(o, e)| json!({"ours": o, "enemy": e})),
                "planes": over.get(&a.region).cloned().unwrap_or_default()})
        })
        .collect();
    (json!(zones), json!(signal))
}

/// The close support decision row with its inputs: per axis region the divisions we attack with,
/// the planes its battles take, our share of the air (unread named), whether it is the main
/// effort, and the close support planes over it after this decision.
fn cas_row(s: &Situation, load: &BTreeMap<(&str, usize), i64>, total: i64) -> Value {
    let planes = |i: usize| load.get(&("cas", i)).copied().unwrap_or(0);
    let main = s.axis.iter().position(|a| a.main);
    let unread: Vec<String> = s
        .axis
        .iter()
        .filter(|a| a.fight > 0 || a.main)
        .flat_map(|a| {
            [
                a.cas_cap.is_none().then(|| format!("cas_cap {}", a.region)),
                a.our_pct.is_none().then(|| format!("our_pct {}", a.region)),
            ]
        })
        .flatten()
        .collect();
    json!({"kind": "cas_on_attack", "by": "lane:air", "phase": format!("{:?}", s.phase),
        "main_region": main.map(|i| s.axis[i].region),
        "cas_planes": total, "over_main": main.map_or(0, planes),
        "over_attacks": (0..s.axis.len()).filter(|i| s.axis[*i].fight > 0).map(planes).sum::<i64>(),
        "regions": s.axis.iter().enumerate().map(|(i, a)| json!({"region": a.region, "main": a.main, "fight": a.fight,
            "cas_cap": a.cas_cap, "our_pct": a.our_pct, "lost": a.lost(), "cas": planes(i)})).collect::<Vec<_>>(),
        "unread": unread,
        "rule": "close support over the main effort while we do not lose the air there or our fighters contest it, up to the planes its battles take; then the next most attacked region with room; in range or rebased to a base with room"})
}

/// THE FIGHTERS FOLLOW THE AIR OVER OUR ATTACKS (pure): while our share of the air over a
/// region our attacks fight in is under `hold_share`, the fighters (a plan row's too) flying
/// over an axis region where our share is at least `hold_share` are spare beyond the planes that keep it there. The planes kept are the
/// region's fighter planes times the power the share needs against the enemy's
/// (`enemy * h / (1 - h)`) over the power we have there now; a fought region keeps one wing at
/// least. The smallest wings go first, so the region keeps its strongest. A live 1939 war bed:
/// the fighters stayed over region 38 at 68-82% ours while our attacks fought under 10-35% ours
/// over region 39 for 18 game days.
pub fn spare_fighters(
    s: &Situation,
    wings: &[Wing],
    free: &dyn Fn(&Wing) -> bool,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let need = front_need(s, wings);
    // the spare planes stop at what the receivers lack: a wing nobody needs keeps its region
    let mut budget: i64 = need.deficit.values().sum();
    if budget <= 0 {
        return out;
    }
    let givers = s
        .axis
        .iter()
        .enumerate()
        .filter(|(i, a)| !need.receivers.contains(i) && (need.executing || a.fight == 0));
    for (_, a) in
        givers.filter(|(_, a)| !a.lost() && a.our_pct.is_some_and(|p| p / 100.0 >= s.hold_share))
    {
        let Some((our, enemy)) = a.power.filter(|(o, _)| *o > 0.0) else {
            continue;
        };
        let mut over: Vec<&Wing> = wings
            .iter()
            .filter(|w| free(w) && w.role == Some("air_superiority") && w.region == Some(a.region))
            .filter(|w| !w.standing_by && w.missions.iter().any(|m| m == "air_superiority"))
            .collect();
        let planes: i64 = over.iter().map(|w| w.planes.max(1)).sum();
        let need = enemy.max(0.0) * s.hold_share / (1.0 - s.hold_share);
        let keep = ((need / our).min(1.0) * planes as f64).ceil() as i64;
        over.sort_by(|x, y| x.planes.cmp(&y.planes).then(x.name.cmp(&y.name)));
        let mut left = planes;
        let mut kept_wings = over.len();
        for w in over {
            let after = left - w.planes.max(1);
            if budget <= 0 || after < keep || (a.fight > 0 && kept_wings <= 1) {
                continue;
            }
            left = after;
            kept_wings -= 1;
            budget -= w.planes.max(1);
            out.insert(w.name.clone());
        }
    }
    out
}

/// The land axis's value against the sea and strategic candidates (pure): to fighters its contact
/// states and attacking divisions; to bombers only the regions where close support pays (our
/// attacks fight there, or none fights anywhere, and the enemy does not hold the air); `first`
/// while the enemy holds the air over a region our attacks fight in (between one half and `hold`
/// the land axis takes its `fighter_need` first, and no row takes a wing flying over an attack:
/// [`plan_wings`]). A live 1939 war bed: the sea
/// candidates' escorts took fighters to sea regions out of reach while our attacks fought under
/// 10% ours, and close support held for lost air stood by while bomber candidates were left.
pub fn land_of(axis: &[AxisRegion], wings: &[Wing], hold: f64) -> sea::Land {
    let fought_any = axis.iter().any(|a| a.fight > 0);
    let pays = |a: &&AxisRegion| !a.lost() && (a.fight > 0 || !fought_any);
    // our planes per unit of our power over the axis: the planes flying over its regions against
    // the power the region read shows there
    let over = |r: i64| {
        wings
            .iter()
            .filter(|w| !w.attached && !w.standing_by && !w.training() && w.region == Some(r))
            .map(|w| w.planes.max(1))
            .sum::<i64>()
    };
    let (planes, power) = axis
        .iter()
        .filter_map(|a| {
            a.power
                .filter(|(o, _)| *o > 0.0)
                .map(|(o, _)| (over(a.region), o))
        })
        .filter(|(n, _)| *n > 0)
        .fold((0i64, 0.0f64), |(n, p), (an, ap)| (n + an, p + ap));
    let per_power = (planes > 0 && power > 0.0).then_some(planes as f64 / power);
    let mut land = sea::Land {
        fighters: axis.iter().map(|a| (a.contact + a.fight) as f64).sum(),
        bombers: axis
            .iter()
            .filter(pays)
            .map(|a| (a.contact + a.fight) as f64)
            .sum(),
        first: axis.iter().any(|a| a.fight > 0 && a.lost()),
        fighter_need: None,
        per_power,
        hold,
    };
    // with a land war on: the planes the fought regions need to reach the hold share
    if fought_any && per_power.is_some() {
        land.fighter_need = Some(
            axis.iter()
                .filter(|a| a.fight > 0)
                .filter_map(|a| a.power)
                .filter_map(|(_, e)| land.planes_for(e))
                .sum(),
        );
    }
    land
}

/// ONE REFUSAL SPEAKS FOR THE BASE (pure): the game refusing wing X a mission over region R from
/// base B for a standing cause (out of range, the game's own check) rules out every wing at B
/// whose range is no greater than X's; each was tried one by one before (a live 1939 war bed: 4
/// region_not_taken refusals over the same sea regions from the same bases).
pub fn widen_refusals(
    refused: &BTreeMap<(String, i64, i64), (GameHour, bool)>,
    wings: &[Wing],
) -> BTreeSet<(String, i64, i64)> {
    let range: BTreeMap<&str, f64> = wings
        .iter()
        .map(|w| (w.name.as_str(), w.range_km))
        .collect();
    let mut out: BTreeSet<(String, i64, i64)> = refused.keys().cloned().collect();
    for ((x, region, base), _) in refused
        .iter()
        .filter(|(k, (_, standing))| *standing && k.1 != NO_REGION)
    {
        let Some(r) = range.get(x.as_str()) else {
            continue;
        };
        for w in wings
            .iter()
            .filter(|w| w.base_id == *base && w.range_km <= *r)
        {
            out.insert((w.name.clone(), *region, *base));
        }
    }
    out
}

/// A core rule's hold on an order (an equal order is still pending, or was refused for the same
/// cause): no answer of the game, so no refusal of the region; the earlier order stands.
fn core_hold(code: &str) -> bool {
    code.contains("unchanged_cause")
}

/// The decided hour of an order dropped at its post (`stale_at_post:<decided>:<now>`).
fn stale_decided(why: &str) -> Option<GameHour> {
    why.strip_prefix("stale_at_post:")?
        .split(':')
        .next()?
        .parse()
        .ok()
}

/// THE SUPERIORITY READ PER FOUGHT REGION (pure), the day row's: per region our attacks fight in,
/// our share and both sides' power; how many we hold (our share at least `hold`), how many the
/// enemy holds, and how many show no air on either side.
pub fn superiority_day(axis: &[AxisRegion], hold: f64) -> Value {
    let fought: Vec<&AxisRegion> = axis.iter().filter(|a| a.fight > 0).collect();
    let held = fought
        .iter()
        .filter(|a| a.our_pct.is_some_and(|p| p / 100.0 >= hold))
        .count();
    let ahead = fought
        .iter()
        .filter(|a| a.our_pct.is_some_and(|p| p >= 50.0))
        .count();
    let lost = fought.iter().filter(|a| a.lost()).count();
    json!({"fought_regions": fought.len(), "held": held, "ahead": ahead, "lost": lost,
        "unshown": fought.len() - ahead - lost, "hold_share": hold,
        "regions": fought.iter().map(|a| json!({"region": a.region, "fight": a.fight, "our_pct": a.our_pct,
            "our_power": a.power.map(|p| p.0), "enemy_power": a.power.map(|p| p.1)})).collect::<Vec<_>>()})
}

/// THE AIR OVER EACH ATTACK, ONCE A DAY (pure): per axis region our attacks fight in, both sides'
/// power and our share, the fighter and close-support planes over it, the orders this hour that
/// send more, and why a kind has none over it; a region where an attack is due and the enemy
/// holds the air too. The decision's inputs (`inputs`: each read, or UNKNOWN), the wings moved
/// this hour, what could not be read, and the moves verified on this read (`verified`). With no
/// attack fighting: the reason, no regions.
pub fn front_support(
    axis: &[AxisRegion],
    wings: &[Wing],
    planned: &Planned,
    hold: f64,
    inputs: Value,
    verified: &[Value],
) -> Value {
    let over = |role: &str, r: i64| -> (usize, i64) {
        let ws: Vec<&Wing> = wings
            .iter()
            .filter(|w| {
                !w.attached
                    && !w.standing_by
                    && w.role == Some(role)
                    && w.region == Some(r)
                    && w.missions.iter().any(|m| m == role)
            })
            .collect();
        (ws.len(), ws.iter().map(|w| w.planes.max(1)).sum())
    };
    let sent = |role: &str, r: i64| -> usize {
        planned
            .wants
            .iter()
            .filter(|w| w.tool == MISSION && w.mission == Some(role) && w.region == Some(r))
            .map(|w| w.wings.len())
            .sum()
    };
    let rebasing: usize = planned
        .wants
        .iter()
        .filter(|w| w.tool == REBASE)
        .map(|w| w.wings.len())
        .sum();
    let has = |role: &str| wings.iter().any(|w| !w.attached && w.role == Some(role));
    let regions: Vec<Value> = axis
        .iter()
        .filter(|a| a.fight > 0 || a.due_short())
        .map(|a| {
            let (fw, fp) = over("air_superiority", a.region);
            let (cw, cp) = over("cas", a.region);
            let (fs, cs) = (sent("air_superiority", a.region), sent("cas", a.region));
            let why_f = (fw == 0).then(|| match () {
                _ if fs > 0 => format!("{fs} fighter wings ordered over it this hour"),
                _ if !has("air_superiority") => "no fighter wing".to_string(),
                _ if rebasing > 0 => format!("{rebasing} wings rebasing forward to bases in reach"),
                _ if a.our_pct.is_none() => "the region read does not show its air: no region is held spare for it".to_string(),
                _ => "no fighter spare: every other region with fighters is under the hold share or its air not shown".to_string(),
            });
            let why_c = (cw == 0).then(|| match () {
                _ if cs > 0 => format!("{cs} close-support wings ordered over it this hour"),
                _ if !has("cas") => "no close-support wing".to_string(),
                _ if a.lost() => "the enemy holds the air over it (our share under one half): close support waits for the fighters".to_string(),
                _ => "close support flies the other attacks by their weight".to_string(),
            });
            json!({"region": a.region, "target": a.target, "fight": a.fight, "due": a.due, "our_pct": a.our_pct,
                "our_power": a.power.map(|p| p.0), "enemy_power": a.power.map(|p| p.1),
                "held": a.our_pct.is_some_and(|p| p / 100.0 >= hold),
                "fighters": {"wings": fw, "planes": fp, "ordered": fs, "why_none": why_f},
                "cas": {"wings": cw, "planes": cp, "ordered": cs, "why_none": why_c}})
        })
        .collect();
    let why = regions.is_empty().then_some(
        "no attack of ours fights in an axis region this game day, and none is due under enemy air",
    );
    let moves: Vec<Value> = planned
        .front
        .iter()
        .map(|m| {
            json!({"wing": m.wing, "role": m.role, "from": m.from, "region": m.region,
        "planes": m.planes, "rebase": m.rebase, "spare": m.spare})
        })
        .collect();
    json!({"regions": regions, "hold_share": hold, "rows_yielded": planned.yielded, "moves": moves, "unknown": planned.unknown,
        "inputs": inputs, "verified": verified, "why_none": why})
}

/// THE MOVE IS VERIFIED BY THE READ (pure): a wing sent over a region of our attacks (`moves`:
/// wing -> region, hour sent, base id) is over that region a game day on, or it is re-decided:
/// the (wing, region, base) returned is not asked again for a game day, so the next region or
/// base is tried. A wing still transferring waits; a wing the read does not show is UNKNOWN and
/// counts as not arrived. Until verified a wing is not moved again (no back and forth).
pub fn verify_moves(
    moves: &mut BTreeMap<String, (i64, GameHour, i64)>,
    wings: &[Wing],
    hour: GameHour,
) -> (Vec<Value>, Vec<(String, i64, i64)>) {
    let (mut verified, mut missed) = (Vec::new(), Vec::new());
    let ripe: Vec<String> = moves
        .iter()
        .filter(|(_, (_, at, _))| hour - *at >= DAY)
        .map(|(n, _)| n.clone())
        .collect();
    for name in ripe {
        let w = wings.iter().find(|w| w.name == name);
        if w.is_some_and(|w| w.transferring) {
            continue;
        }
        let Some((region, at, base)) = moves.remove(&name) else {
            continue;
        };
        let now = w.and_then(|w| w.region);
        let arrived = now == Some(region);
        if !arrived {
            missed.push((name.clone(), region, w.map_or(base, |w| w.base_id)));
        }
        verified.push(json!({"wing": name, "region": region, "sent_hour": at, "arrived": arrived,
            "over_now": if w.is_some() { json!(now) } else { json!("UNKNOWN") },
            "then": if arrived { "kept over the region" } else { "re-decided: not asked over that region from that base for a game day" }}));
    }
    (verified, missed)
}

/// An order sent and not judged yet.
#[derive(Clone, Debug)]
struct Sent {
    want: Want,
    hour: GameHour,
    /// per wing its base id when sent
    bases: Vec<(String, i64)>,
}

/// The air lane.
#[derive(Default)]
pub struct AirLane {
    geo: BTreeMap<i64, Geo>,
    own: BTreeSet<i64>,
    states_day: Option<GameHour>,
    sup: BTreeMap<i64, f64>,
    /// our and the enemy's air power per region (the same read)
    power: BTreeMap<i64, (f64, f64)>,
    /// the last hoi4_air_regions body (the air without a land front reads both sides' power)
    regions_body: Option<Value>,
    /// the last choice of missions without a land front (its record is written on change)
    sea_seen: String,
    regions_day: Option<GameHour>,
    sent: BTreeMap<String, Sent>,
    /// (wing, region or NO_REGION, base id) -> (hour, the refusal stands while the base does)
    refused: BTreeMap<(String, i64, i64), (GameHour, bool)>,
    /// per country tag, the hour its states were last read (the map of the axis)
    read_tags: BTreeMap<String, GameHour>,
    /// the hour an enemy's states were first wanted and not read yet
    awaiting_since: Option<GameHour>,
    /// the plan rows last recorded (ids flown, count unread)
    rows_seen: String,
    rows_unread: usize,
    /// the states the unread rows' conditions name (read by id the next hour)
    row_states: BTreeSet<i64>,
    base_refused: BTreeMap<(String, i64), GameHour>,
    /// the operations row's hour last decided on
    ops_seen: Option<i64>,
    decided: Option<GameHour>,
    day_row: Option<GameHour>,
    war_seen: bool,
    told: BTreeMap<String, GameHour>,
    /// per wing, the state its last mission read back applied named
    flown: BTreeMap<String, i64>,
    /// per state, the air region the game flew a mission over it in (learned from the wings)
    learned: BTreeMap<i64, i64>,
    /// per state, the last hour our attacks fought in it and the divisions they engaged
    fought: BTreeMap<i64, (GameHour, usize)>,
    /// per state: the close support planes the battles we attacked in it last took, when read
    cas_caps: BTreeMap<i64, (GameHour, i64)>,
    /// the hour of the last close support row
    cas_row_at: Option<GameHour>,
    /// per wing sent over a region of our attacks: (region, hour sent, base id), verified on the
    /// read a game day on; the wing is not re-decided before (no back and forth)
    front_moves: BTreeMap<String, (i64, GameHour, i64)>,
    /// per wing, the plan row the last order gave it ([`Situation::bound`])
    row_bound: BTreeMap<String, String>,
    /// the target states of the plan's landings not read yet, and while a landing wants air the
    /// air bases whose state is not read (a base in a state we control is usable: its place is
    /// the range estimate)
    landing_states: BTreeSet<i64>,
    /// per wing, the hour it was first read training (the game's training cap counts from it)
    train_since: BTreeMap<String, GameHour>,
    /// per wing taken off training at the cap: its planes then (it trains again once more joined)
    train_done: BTreeMap<String, i64>,
    /// wings asked alone after a group training order the game did not take: the cause is the
    /// game's per wing (a transport in the group kept three fighters from training)
    train_solo: BTreeSet<String>,
    /// the fuel stock read once a game day (hour, stock): the net per day
    fuel_samples: Vec<(GameHour, f64)>,
    resources_day: Option<GameHour>,
}

/// The fuel read for training: the stock, capacity (hoi4_resources) and the days it lasts at the
/// present use (the top bar), the net per day measured, the plan's reserve (`manage.air_training_fuel`:
/// the share of capacity the first operation needs), burn per training plane a day
/// (`manage.air_training_burn`) and the training cap in days (`manage.air_training_days`, from the
/// game's defines AIR_WING_XP_TRAINING_MAX / AIR_WING_XP_TRAINING_MISSION_GAIN_DAILY).
#[derive(Clone, Debug, PartialEq)]
pub struct TrainFuel {
    pub days: Result<f64, String>,
    pub need_days: f64,
    pub stock: Option<f64>,
    pub capacity: Option<f64>,
    pub net: Option<f64>,
    pub reserve_share: Option<f64>,
    pub burn: Option<f64>,
    pub horizon: Option<f64>,
}

/// The training verdict: whether wings may start, how many more planes the budget carries (None:
/// no plane bound read), whether the training wings stand down, why, and the row of its inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainVerdict {
    pub start: bool,
    pub planes_more: Option<i64>,
    pub stand_down: bool,
    pub why: String,
    pub row: Value,
}

/// The top bar's fuel field in days: its value in its unit (the game shows days, then years past
/// a year: "3.8 y" was read as 3.8 days and stopped all training for three years). An unread
/// field or an unknown unit is an error, never a number.
pub fn fuel_days(field: &Value) -> Result<f64, String> {
    let Some(v) = field["value"].as_f64() else {
        return Err("UNKNOWN: the fuel field (country read) has no value".into());
    };
    let per = match field["unit"].as_str() {
        Some("days") | Some("day") | Some("d") => 1.0,
        Some("years") | Some("year") | Some("y") => 365.0,
        Some("months") | Some("month") => 30.0,
        Some("hours") | Some("h") => 1.0 / 24.0,
        u => {
            return Err(format!(
                "UNKNOWN: the fuel field's unit {u:?} (display {})",
                field["display"]
            ))
        }
    };
    Ok(v * per)
}

/// THE TRAINING FUEL BUDGET (pure): wings train while the fuel lasts past the operation's deadline at
/// the present use and the stock at the end of the training cap (now, plus the net per day over the
/// cap; before the net is measured, the stock less the planes training at the plan's burn) stays
/// over the reserve the first operation needs. The planes more the budget carries are the room over
/// the reserve at the burn per plane over the cap. An unread input is named and counts against
/// starting; it never stands wings down.
pub fn training_fuel(f: &TrainFuel, planes_training: i64) -> TrainVerdict {
    let mut row = json!({"days_left": f.days.as_ref().ok(), "need_days": f.need_days, "stock": f.stock,
        "capacity": f.capacity, "net_per_day": f.net, "reserve_share": f.reserve_share, "burn_per_plane": f.burn,
        "cap_days": f.horizon, "planes_training": planes_training});
    let mut unknown: Vec<String> = Vec::new();
    let verdict = |start: bool,
                   more: Option<i64>,
                   down: bool,
                   why: String,
                   mut row: Value,
                   unknown: &[String]| {
        row["unknown"] = json!(unknown);
        row["start"] = json!(start);
        row["stand_down"] = json!(down);
        row["planes_more"] = json!(more);
        row["why"] = json!(why);
        TrainVerdict {
            start,
            planes_more: more,
            stand_down: down,
            why,
            row,
        }
    };
    let days = match &f.days {
        Ok(d) => *d,
        Err(e) => {
            unknown.push(e.clone());
            return verdict(
                false,
                Some(0),
                false,
                format!("no wing starts: {e}"),
                row,
                &unknown,
            );
        }
    };
    if days < f.need_days {
        let why = format!("the fuel lasts {days:.0} days at the present use, under the operation's {:.0}-day deadline", f.need_days);
        return verdict(false, Some(0), planes_training > 0, why, row, &unknown);
    }
    let (Some(stock), Some(cap)) = (f.stock, f.capacity) else {
        unknown.push("UNKNOWN: fuel stock or capacity (hoi4_resources) unread".into());
        let why = format!("the fuel lasts {days:.0} days at the present use, over the {:.0}-day deadline; the stock is unread: the days rule alone", f.need_days);
        return verdict(true, None, false, why, row, &unknown);
    };
    let Some(share) = f.reserve_share else {
        unknown.push("UNKNOWN: the reserve (manage.air_training_fuel) is not in the plan".into());
        return verdict(
            false,
            Some(0),
            false,
            "no wing starts: the reserve the first operation needs is unknown".into(),
            row,
            &unknown,
        );
    };
    let reserve = share * cap;
    let horizon = f.horizon.unwrap_or(0.0);
    if f.horizon.is_none() {
        unknown.push("UNKNOWN: the training cap (manage.air_training_days)".into());
    }
    let end = match (f.net, f.burn) {
        (Some(net), _) => stock + net * horizon,
        (None, Some(b)) => stock - b * planes_training as f64 * horizon,
        (None, None) => stock,
    };
    row["reserve"] = json!(reserve.round());
    row["end_of_cap"] = json!(end.round());
    if end < reserve {
        let why = format!("the stock {stock:.0} ends the {horizon:.1}-day cap at {end:.0}, under the reserve {reserve:.0} ({share} of {cap:.0})");
        return verdict(false, Some(0), planes_training > 0, why, row, &unknown);
    }
    let more = match f.burn.filter(|_| horizon > 0.0) {
        Some(b) => Some(((end - reserve) / (b * horizon)).floor() as i64),
        None => {
            unknown.push("UNKNOWN: the burn per training plane (manage.air_training_burn)".into());
            (planes_training > 0).then_some(0)
        }
    };
    let why = format!("the stock {stock:.0} ends the {horizon:.1}-day cap at {end:.0}, over the reserve {reserve:.0}: {} more planes",
        more.map_or("no bound on".to_string(), |m| m.to_string()));
    verdict(more.is_none_or(|m| m > 0), more, false, why, row, &unknown)
}

/// The training orders shaped by the cap, the budget and the per-wing cause (pure): a wing trained
/// to the cap trains again only once more planes joined it; the planes the budget carries start,
/// the rest wait with the budget's reason; a wing of a group the game did not take goes alone.
/// Returns the orders and each wing left out with its reason.
pub fn shape_training(
    wants: Vec<Want>,
    wings: &[Wing],
    done: &BTreeMap<String, i64>,
    solo: &BTreeSet<String>,
    budget: &TrainVerdict,
) -> (Vec<Want>, Vec<(String, String)>) {
    let planes = |n: &str| wings.iter().find(|w| w.name == n).map_or(0, |w| w.planes);
    let mut out = Vec::new();
    let mut left = Vec::new();
    let mut room = budget.planes_more;
    for w in wants {
        if w.mission != Some("training") {
            out.push(w);
            continue;
        }
        let mut go = Vec::new();
        for n in &w.wings {
            if let Some(p) = done.get(n).filter(|p| planes(n) <= **p) {
                left.push((n.clone(), format!("trained to the game's cap with {p} planes: trains again once new planes join")));
                continue;
            }
            if let Some(r) = room {
                if planes(n) > r {
                    left.push((
                        n.clone(),
                        format!(
                            "fuel budget: {} planes over the {r} the budget carries ({})",
                            planes(n),
                            budget.why
                        ),
                    ));
                    continue;
                }
                room = Some(r - planes(n));
            }
            go.push(n.clone());
        }
        let (alone, group): (Vec<String>, Vec<String>) =
            go.into_iter().partition(|n| solo.contains(n));
        for n in alone {
            out.push(Want {
                wings: vec![n],
                why: format!(
                    "{}; alone: the group order was not taken, the game's cause is per wing",
                    w.why
                ),
                ..w.clone()
            });
        }
        if !group.is_empty() {
            out.push(Want { wings: group, ..w });
        }
    }
    (out, left)
}

/// THE AIR REGION OF A STATE, LEARNED FROM THE GAME: a wing whose mission over state S was read
/// back applied now flies over region R, so S lies in R. The states read gives no region for some
/// states (the axis then keys them by -S); a wing flying over R was never seen as flying over the
/// axis and was sent the same mission again (a live 1939 war bed: KG 3 'Blitz' close support over state 87
/// verified at six hours, the axis region read -87, the wing over region 38). Pure; learned regions
/// fill the geo's gaps only, never replace a read.
pub fn learn_regions(
    geo: &mut BTreeMap<i64, Geo>,
    learned: &mut BTreeMap<i64, i64>,
    wings: &[Wing],
    flown: &BTreeMap<String, i64>,
) {
    for w in wings {
        if let (Some(r), Some(st)) = (w.region, flown.get(&w.name)) {
            learned.insert(*st, r);
        }
    }
    for (st, r) in learned.iter() {
        if let Some(g) = geo.get_mut(st) {
            g.region.get_or_insert(*r);
        }
    }
}

fn player(pic: &Picture) -> Option<String> {
    pic.get("clock")
        .and_then(|c| {
            c["player"]
                .as_str()
                .or(c["tag"].as_str())
                .map(str::to_string)
        })
        .or_else(|| {
            pic.get("wars")
                .and_then(|w| w["player"].as_str().map(str::to_string))
        })
}

fn own_args(tag: &str) -> Value {
    json!({"query": tag, "owned_only": true, "limit": 1000})
}

fn enemy_args(tag: &str) -> Value {
    json!({"query": tag, "limit": 300})
}

fn at_war(pic: &Picture) -> bool {
    pic.get("wars")
        .is_some_and(|w| w["wars"]["at_war"] == json!(true))
}

impl AirLane {
    fn phase(&self, pic: &Picture, ops: &[Operation]) -> Phase {
        let war = pic
            .get("wars")
            .map(|w| strs(&w["wars"]["enemies"]))
            .unwrap_or_default();
        let fights = |op: &Operation| enemies_of(op, &self.geo).iter().any(|e| war.contains(e));
        if at_war(pic) && (ops.is_empty() || ops.iter().any(fights)) {
            Phase::War
        } else if !ops.is_empty() {
            Phase::Prepare
        } else if at_war(pic) {
            Phase::War
        } else {
            Phase::Peace
        }
    }

    /// The training fuel's inputs from the picture, the resources read and the plan (see
    /// [`training_fuel`]); the stock is sampled once a game day for the net per day.
    fn train_fuel(&mut self, pic: &Picture, plan: &Value) -> TrainFuel {
        let res = pic
            .extra
            .iter()
            .find(|(k, _)| k.starts_with(RESOURCES))
            .map(|(_, v)| v.clone());
        let stock = res.as_ref().and_then(|r| r["fuel"]["stock"].as_f64());
        if let Some(s) = stock {
            if self
                .fuel_samples
                .last()
                .is_none_or(|(h, _)| pic.hour - h >= DAY)
            {
                self.fuel_samples.push((pic.hour, s));
                if self.fuel_samples.len() > 8 {
                    self.fuel_samples.remove(0);
                }
            }
        }
        let net = match (self.fuel_samples.first(), self.fuel_samples.last()) {
            (Some(&(a, x)), Some(&(b, y))) if b - a >= 2 * DAY => {
                Some((y - x) / ((b - a) as f64 / DAY as f64))
            }
            _ => None,
        };
        let m = &plan["manage"];
        TrainFuel {
            days: fuel_days(
                pic.get("country")
                    .map(|c| &c["fields"]["fuel"])
                    .unwrap_or(&Value::Null),
            ),
            need_days: plan["units"]["assess"]["deadline_days"]
                .as_i64()
                .unwrap_or(crate::exec_units::assess::AssessParams::default().deadline_days)
                as f64,
            stock,
            capacity: res
                .as_ref()
                .and_then(|r| r["fuel"]["capacity"].as_f64())
                .filter(|c| *c > 0.0),
            net,
            reserve_share: m["air_training_fuel"]
                .as_f64()
                .filter(|r| (0.0..=1.0).contains(r)),
            burn: m["air_training_burn"]
                .as_f64()
                .filter(|b| *b > 0.0 && b.is_finite()),
            horizon: m["air_training_days"].as_f64().filter(|d| *d > 0.0),
        }
    }

    fn take_reads(&mut self, pic: &Picture) {
        let mut read = false;
        for (k, v) in &pic.extra {
            if let Some(rest) = k.strip_prefix(STATES) {
                let own = k.contains("\"owned_only\":true");
                let args: Value = serde_json::from_str(rest.trim()).unwrap_or(Value::Null);
                if let Some(q) = args["query"].as_str() {
                    self.read_tags.insert(q.to_string(), pic.hour);
                }
                for (id, g) in geo_of(v) {
                    if own {
                        self.own.insert(id);
                    }
                    self.geo.insert(id, g);
                }
                read = true;
            } else if k.starts_with(REGIONS) {
                self.sup = superiority_of(v);
                self.power = powers_of(v);
                self.regions_body = Some((**v).clone());
                self.regions_day = Some(pic.hour);
            } else if k.starts_with(RESOURCES) {
                self.resources_day = Some(pic.hour);
            }
        }
        if read {
            self.states_day = Some(pic.hour);
        }
    }

    /// The countries whose states the axis is drawn over: the operations' enemies (named, or the
    /// owner of their objective) and the war's enemies with a land front.
    fn wanted_tags(&self, pic: &Picture, ops: &[Operation]) -> BTreeSet<String> {
        let mut tags: BTreeSet<String> =
            ops.iter().flat_map(|o| enemies_of(o, &self.geo)).collect();
        if let Some(w) = pic.get("wars") {
            let no_land = strs(&w["wars"]["no_land_front"]);
            tags.extend(
                strs(&w["wars"]["enemies"])
                    .into_iter()
                    .filter(|t| !no_land.contains(t)),
            );
        }
        tags
    }

    /// The wanted countries whose states were never read: the axis over them would be drawn
    /// without their regions or places (a mission per state, out of range unseen).
    fn unread_tags(&self, pic: &Picture, ops: &[Operation]) -> BTreeSet<String> {
        self.wanted_tags(pic, ops)
            .into_iter()
            .filter(|t| !self.read_tags.contains_key(t))
            .collect()
    }

    fn judge(&mut self, outcomes: &[Outcome], hour: GameHour, d: &mut Decision) {
        for o in outcomes.iter().filter(|o| o.lane == "air") {
            let Some(sent) = self.sent.get(&o.id).cloned() else {
                continue;
            };
            match &o.result {
                Result_::Pending => continue,
                Result_::Applied => {
                    for w in &sent.want.wings {
                        self.train_solo.remove(w);
                    }
                    if let (MISSION, Some(st)) = (sent.want.tool, sent.want.state) {
                        for w in &sent.want.wings {
                            self.flown.insert(w.clone(), st);
                        }
                    }
                }
                // the drop of an older copy of an order sent again since: the newer stands
                Result_::Deferred(why) if stale_decided(why).is_some_and(|h| h < sent.hour) => {
                    continue
                }
                Result_::Deferred(_) => {}
                // a core rule held it (an equal order pending): the wing keeps that order and row
                Result_::Refused(why) if core_hold(why) => continue,
                Result_::Refused(why) if already_flown(why) => {
                    if let (MISSION, Some(st)) = (sent.want.tool, sent.want.state) {
                        for w in &sent.want.wings {
                            self.flown.insert(w.clone(), st);
                        }
                    }
                }
                // a GROUP's training the game did not take is re-decided at once, each wing alone:
                // the cause is per wing (a transport the game gives no training kept three
                // fighters of its base from training), so no refusal is kept for the group
                Result_::Refused(why) | Result_::Diverged(why)
                    if sent.want.mission == Some("training") && sent.want.wings.len() > 1 =>
                {
                    self.train_solo.extend(sent.want.wings.iter().cloned());
                    d.records.push(json!({"kind": "verdict", "by": "lane:air", "order": o.id, "tool": o.tool,
                        "result": format!("{:?}", o.result), "wings": sent.want.wings, "why": why,
                        "then": "each wing of the group is asked alone in this decision: the one the game refuses is found by its own answer"}));
                }
                Result_::Refused(why) | Result_::Diverged(why) => {
                    // a refused move is re-decided at once, not after its verification day
                    for w in &sent.want.wings {
                        self.front_moves.remove(w);
                    }
                    {
                        // a wing asked alone whose training the game does not take (the mission bit
                        // not set: its type has no training) is not asked again from that base
                        let standing = standing_refusal(why)
                            || (sent.want.mission == Some("training")
                                && why.contains("mission_not_taken"));
                        for (wing, base) in &sent.bases {
                            match (sent.want.tool, sent.want.region, sent.want.state) {
                                (MISSION, r, _) => {
                                    self.refused.insert(
                                        (wing.clone(), r.unwrap_or(NO_REGION), *base),
                                        (hour, standing),
                                    );
                                }
                                (REBASE, _, Some(st)) => {
                                    self.base_refused.insert((wing.clone(), st), hour);
                                }
                                _ => {}
                            }
                        }
                    }
                    d.records.push(json!({"kind": "verdict", "by": "lane:air", "order": o.id, "tool": o.tool,
                        "result": format!("{:?}", o.result), "wings": sent.want.wings, "why": why,
                        "then": "the wing is not asked over that region from that base again: the next region or a nearer base is tried"}));
                }
            }
            self.sent.remove(&o.id);
        }
        // an order with no verdict a game day on is judged by the read
        self.sent.retain(|_, s| hour - s.hour < DAY);
        // a rebase refusal is asked again after a game day
        self.base_refused.retain(|_, at| hour - *at < DAY);
    }
}

impl Lane for AirLane {
    fn name(&self) -> &'static str {
        "air"
    }

    fn sections(&self) -> &[&'static str] {
        &["air", "wars", "battles", "fleets"]
    }

    fn extra_reads(&self, pic: &Picture, mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let ops = operations(mem);
        let fighting = at_war(pic) || !ops.is_empty();
        if self.states_day.is_none_or(|d| pic.hour - d >= DAY)
            || ops
                .iter()
                .any(|o| o.objective.is_some_and(|s| !self.geo.contains_key(&s)))
        {
            if let Some(tag) = player(pic) {
                out.push((STATES.to_string(), own_args(&tag)));
            }
            let mut tags: BTreeSet<String> = ops.iter().flat_map(|o| o.enemies.clone()).collect();
            if let Some(w) = pic.get("wars") {
                tags.extend(
                    strs(&w["wars"]["enemies"])
                        .into_iter()
                        .filter(|t| !strs(&w["wars"]["no_land_front"]).contains(t)),
                );
            }
            tags.extend(self.wanted_tags(pic, &ops));
            for t in tags {
                out.push((STATES.to_string(), enemy_args(&t)));
            }
        } else {
            // a country the axis now runs over is read at once, never a day late
            for t in self.unread_tags(pic, &ops) {
                out.push((STATES.to_string(), enemy_args(&t)));
            }
            // an objective whose owner is not known yet: that state alone
            for o in ops.iter().filter(|o| o.enemies.is_empty()) {
                if let Some(s) = o.objective.filter(|s| !self.geo.contains_key(s)) {
                    out.push((STATES.to_string(), json!({"query": s.to_string()})));
                }
            }
        }
        // a state a plan row's condition names, never read yet
        for st in self
            .row_states
            .iter()
            .chain(&self.landing_states)
            .filter(|st| !self.geo.contains_key(st))
        {
            out.push((STATES.to_string(), json!({"query": st.to_string()})));
        }
        if fighting && self.regions_day.is_none_or(|d| pic.hour - d >= DAY) {
            out.push((REGIONS.to_string(), json!({})));
        }
        // the training budget's stock and capacity, once a game day while no operation runs
        if !fighting && self.resources_day.is_none_or(|d| pic.hour - d >= DAY) {
            out.push((RESOURCES.to_string(), json!({})));
        }
        out
    }

    fn due(&self, pic: &Picture, mem: &dyn Memory) -> bool {
        let Some(last) = self.decided else {
            return true;
        };
        pic.hour - last >= DAY
            || ["air", "wars"].iter().any(|s| pic.changed.contains(*s))
            || mem.get(OPERATION_ROW).and_then(|r| r["hour"].as_i64()) != self.ops_seen
            || !self.sent.is_empty()
            || self.awaiting_since.is_some()
    }

    fn decide(
        &mut self,
        pic: &Picture,
        mem: &dyn Memory,
        plan: &Value,
        outcomes: &[Outcome],
        _broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = Decision::default();
        let hour = pic.hour;
        self.decided = Some(hour);
        self.ops_seen = mem.get(OPERATION_ROW).and_then(|r| r["hour"].as_i64());
        self.take_reads(pic);
        self.judge(outcomes, hour, &mut d);
        let Some(air) = pic.get("air") else {
            return d;
        };
        let Some(wars) = pic.get("wars") else {
            return d;
        };
        let ops = operations(mem);
        let phase = self.phase(pic, &ops);
        // before the first read of an enemy's states lands, no mission is planned over them (it
        // would name each contact state as a region of its own and go out of range unseen); the
        // read is asked this hour, and a read that never lands holds the lane a game day at most
        let unread = if phase == Phase::Peace {
            BTreeSet::new()
        } else {
            self.unread_tags(pic, &ops)
        };
        if unread.is_empty() {
            self.awaiting_since = None;
        } else {
            let since = *self.awaiting_since.get_or_insert(hour);
            if hour - since < DAY {
                if since == hour {
                    d.records.push(json!({"kind": "wait", "by": "lane:air", "phase": format!("{phase:?}"),
                        "why": format!("the states of {} are read first: the axis is drawn over their regions", unread.into_iter().collect::<Vec<_>>().join(", "))}));
                }
                return d;
            }
        }
        let wings = wings_of(air);
        learn_regions(&mut self.geo, &mut self.learned, &wings, &self.flown);
        // where our attacks fought within the last game day (a battle read flickers by the hour)
        if let Some(b) = pic.get("battles") {
            for (st, n) in attacks_of(b) {
                self.fought.insert(st, (hour, n));
            }
            for (st, c) in cas_caps_of(b) {
                self.cas_caps.insert(st, (hour, c));
            }
        }
        self.fought.retain(|_, (at, _)| hour - *at < DAY);
        self.cas_caps.retain(|_, (at, _)| hour - *at < DAY);
        let mut axis = if phase == Phase::Peace {
            Vec::new()
        } else {
            axis(wars, &ops, &self.geo, &self.sup)
        };
        if phase == Phase::War {
            let attacks: BTreeMap<i64, usize> =
                self.fought.iter().map(|(st, (_, n))| (*st, *n)).collect();
            weigh(&mut axis, &attacks, &self.geo, &self.sup);
            let caps: BTreeMap<i64, i64> =
                self.cas_caps.iter().map(|(st, (_, c))| (*st, *c)).collect();
            cap_regions(&mut axis, &caps, &self.geo);
        }
        let main_how = mark_main(&mut axis, &ops, &self.geo);
        for a in axis.iter_mut() {
            a.power = self.power.get(&a.region).copied();
        }
        let hold = hold_share(plan);
        // no rebase before the own states are read (the air read lists other countries' bases
        // too); a base in a state we control (occupied, read) is ours to use
        let me = player(pic).unwrap_or_default();
        let usable: BTreeSet<i64> = self
            .own
            .iter()
            .copied()
            .chain(
                self.geo
                    .iter()
                    .filter(|(_, g)| g.controller == me)
                    .map(|(id, _)| *id),
            )
            .collect();
        let bases = if self.own.is_empty() {
            Vec::new()
        } else {
            bases_of(air, &usable)
        };
        // THE MOVE IS VERIFIED BY THE READ: a wing sent over a region of our attacks is over it a
        // game day on, or it is re-decided (not asked over that region from that base for a game
        // day: the next region or base is tried); until then it is not moved again
        let (verified, missed) = verify_moves(&mut self.front_moves, &wings, hour);
        for k in missed {
            self.refused.insert(k, (hour, false));
        }
        let pending: BTreeSet<String> = self
            .sent
            .values()
            .flat_map(|s| s.want.wings.clone())
            .chain(self.front_moves.keys().cloned())
            .collect();
        // a refusal stands while the wing's base is the one it was refused from
        let bases_now: BTreeMap<&str, i64> =
            wings.iter().map(|w| (w.name.as_str(), w.base_id)).collect();
        self.refused.retain(|(w, _, b), (at, standing)| {
            bases_now.get(w.as_str()) == Some(b) && (*standing || hour - *at < DAY)
        });
        let refused = widen_refusals(&self.refused, &wings);
        let base_refused: BTreeSet<(String, i64)> = self.base_refused.keys().cloned().collect();
        let (mut rows, unread_rows) = plan_rows(plan, wars, &self.geo, &me, hour);
        if phase != Phase::Peace {
            let planes = |role: &str| {
                wings
                    .iter()
                    .filter(|w| !w.attached && w.role == Some(role))
                    .map(|w| w.planes.max(1))
                    .sum::<i64>()
            };
            let share = plan["air"]["landing_share"]
                .as_f64()
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let (landing, unread) = invasion_rows(
                plan,
                wars,
                &self.geo,
                &me,
                hour,
                (planes("air_superiority"), planes("cas")),
                share,
            );
            self.landing_states = unread.into_iter().collect();
            if !landing.is_empty() {
                // the bases not read yet, a few an hour, for the range to the landing zone
                let all = bases_of(air, &BTreeSet::new());
                self.landing_states.extend(
                    all.iter()
                        .map(|b| b.state)
                        .filter(|st| !self.geo.contains_key(st))
                        .take(BATCH / 3),
                );
            }
            rows.extend(landing);
            // without a land front too: the sea theatres' landing zones, our regions the enemy
            // holds the air over, enemy fleets, ports and industry in reach, by value
            if phase == Phase::War {
                let weights = sea::Weights::from_plan(plan);
                let inputs = sea::Inputs {
                    theatre: mem.get(crate::exec_theatre::THEATRE_ROW),
                    air_regions: self.regions_body.as_ref(),
                    fleets: pic.get("fleets"),
                    geo: &self.geo,
                    own: &self.own,
                    sup: &self.sup,
                };
                let cands = sea::candidates(&inputs, &weights);
                let land = land_of(&axis, &wings, hold);
                let keep: BTreeSet<(String, i64)> = self
                    .sent
                    .values()
                    .filter(|x| x.want.tool == MISSION)
                    .filter_map(|x| Some((x.want.mission?.to_string(), x.want.region?)))
                    .collect();
                let air_read = sea::AirRead {
                    sup: &self.sup,
                    power: &self.power,
                    keep: &keep,
                };
                let (extra, record) = sea::rows(&cands, &wings, &rows, land, &air_read, &weights);
                let sig = record["chosen"].to_string();
                if sig != self.sea_seen && !cands.is_empty() {
                    self.sea_seen = sig;
                    let mut r = record;
                    r["kind"] = json!("air_sea_axis");
                    r["by"] = json!("lane:air");
                    r["candidates"] = json!(cands.len());
                    d.records.push(r);
                }
                rows.extend(extra);
            }
        }
        let row_ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        if row_ids.join(",") != self.rows_seen || unread_rows.len() != self.rows_unread {
            self.rows_seen = row_ids.join(",");
            self.rows_unread = unread_rows.len();
            self.row_states = unread_rows
                .iter()
                .flat_map(|(_, c)| named_states(c))
                .filter(|st| !self.geo.contains_key(st))
                .collect();
            d.records.push(json!({"kind": "plan_rows", "by": "lane:air", "active": row_ids,
                "unread": unread_rows.iter().map(|(id, c)| json!({"row": id, "condition": c})).collect::<Vec<_>>(),
                "why": "the plan's air rows flown now; an unread row waits on an atom the picture does not show"}));
        }
        // the training clock per wing (from the first read that shows it training) and the budget
        for w in wings.iter().filter(|w| w.training()) {
            self.train_since.entry(w.name.clone()).or_insert(hour);
        }
        self.train_since
            .retain(|n, _| wings.iter().any(|w| w.name == *n && w.training()));
        let tf = self.train_fuel(pic, plan);
        let cap_days = tf.horizon;
        let budget = training_fuel(
            &tf,
            wings
                .iter()
                .filter(|w| w.training())
                .map(|w| w.planes)
                .sum(),
        );
        let s = Situation {
            phase,
            axis: &axis,
            geo: &self.geo,
            km_per_unit: air["km_per_pixel"].as_f64().filter(|k| *k > 0.0),
            pending: &pending,
            refused: &refused,
            base_refused: &base_refused,
            fuel_ok: budget.start,
            rows: &rows,
            hold_share: hold,
            bound: &self.row_bound,
        };
        let mut planned = plan_wings(&s, &wings, &bases);
        // a wing ordered this decision belongs to the row that took it, or to none; the others
        // keep their row while it lasts (a row gone frees its wings)
        let ordered: BTreeSet<String> = planned
            .wants
            .iter()
            .flat_map(|w| w.wings.iter().cloned())
            .collect();
        let row_ids: BTreeSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        self.row_bound
            .retain(|w, r| !ordered.contains(w) && row_ids.contains(r.as_str()));
        self.row_bound.extend(planned.bound.iter().cloned());
        let (wants, mut not_training) = shape_training(
            std::mem::take(&mut planned.wants),
            &wings,
            &self.train_done,
            &self.train_solo,
            &budget,
        );
        planned.wants = wants;
        // in peace: a wing trained to the cap, or every training wing when the fuel budget fails,
        // stands down (one hold order a wing; the cap's wing trains again once new planes join)
        if phase == Phase::Peace {
            for w in wings
                .iter()
                .filter(|w| w.training() && !pending.contains(&w.name))
            {
                let since = self.train_since.get(&w.name).copied().unwrap_or(hour);
                let capped = cap_days.is_some_and(|c| (hour - since) as f64 >= c * DAY as f64);
                if !(capped || budget.stand_down) {
                    continue;
                }
                let why = if capped {
                    self.train_done.insert(w.name.clone(), w.planes);
                    format!("trained {:.1} days, the game's training cap (manage.air_training_days): no more experience, only fuel and accidents", (hour - since) as f64 / DAY as f64)
                } else {
                    format!("fuel budget: {}", budget.why)
                };
                not_training.push((w.name.clone(), why.clone()));
                planned.wants.push(Want {
                    tool: HOLD,
                    mission: None,
                    state: None,
                    region: None,
                    wings: vec![w.name.clone()],
                    why,
                });
            }
        }
        // every standing-by wing with no training order and no other reason gets the budget's or
        // the refusal's reason (the day row counts them: no wing stands without one)
        if phase == Phase::Peace {
            let ordered: BTreeSet<&str> = planned
                .wants
                .iter()
                .flat_map(|w| w.wings.iter().map(String::as_str))
                .collect();
            for w in wings
                .iter()
                .filter(|w| w.standing_by && !ordered.contains(w.name.as_str()))
            {
                if not_training.iter().any(|(n, _)| *n == w.name) {
                    continue;
                }
                let why = if refused.contains(&(w.name.clone(), NO_REGION, w.base_id)) {
                    "the game does not take training for this wing from its base (its own answer; asked again from another base)".to_string()
                } else if pending.contains(&w.name) {
                    "an order is out for it".to_string()
                } else if !budget.start {
                    budget.why.clone()
                } else {
                    "attached, transferring or kept by a plan row".to_string()
                };
                not_training.push((w.name.clone(), why));
            }
        }
        // the close support row once a game day, and whenever it moves wings
        let cas_moved = planned.wants.iter().any(|w| w.mission == Some("cas"));
        if cas_moved || self.cas_row_at.is_none_or(|t| hour - t >= DAY) {
            for mut r in std::mem::take(&mut planned.records) {
                self.cas_row_at = Some(hour);
                r["main_from"] = json!(main_how);
                r["hour"] = json!(hour);
                d.records.push(r);
            }
        }
        // the decision's inputs: each read with its hour, or UNKNOWN (an unread battle read shows
        // no attack: no spare fighter moves for it)
        let inputs = json!({"phase": format!("{phase:?}"),
            "hold_share": {"value": hold, "from": if plan["air"]["hold_share"].is_number() { "plan air.hold_share" } else { "default" }},
            "operations_row_hour": self.ops_seen.map_or(json!("UNKNOWN"), |h| json!(h)),
            "battles": if pic.get("battles").is_some() { json!("read") } else { json!("UNKNOWN") },
            "air_regions_day": self.regions_day.map_or(json!("UNKNOWN"), |h| json!(h)),
            "plan_rows": rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>()});
        let front_any = !planned.front.is_empty() || !verified.is_empty();
        let mut support = Some(front_support(
            &axis, &wings, &planned, hold, inputs, &verified,
        ));
        for m in planned.front.iter().filter(|m| !m.rebase) {
            self.front_moves.insert(
                m.wing.clone(),
                (
                    m.region,
                    hour,
                    bases_now.get(m.wing.as_str()).copied().unwrap_or(0),
                ),
            );
        }
        for w in planned.wants {
            let key = format!(
                "air:{}:{}:{}:{}",
                w.tool,
                w.mission.unwrap_or(""),
                w.state.or(w.region.map(|r| -r)).unwrap_or(0),
                w.wings.join(",")
            );
            let id = crate::exec_core::request_id(&key);
            let mut args = if w.wings.len() == 1 {
                json!({"wing": w.wings[0]})
            } else {
                json!({"wings": w.wings})
            };
            if let Some(m) = w.mission {
                args["mission"] = json!(m);
            }
            if let Some(st) = w.state {
                args["state_id"] = json!(st);
            } else if let (MISSION, Some(r)) = (w.tool, w.region) {
                args["region"] = json!(r);
            }
            let mut o = Order::new("air", id.clone(), w.tool, args);
            o.objects = w.wings.iter().map(|n| format!("wing:{n}")).collect();
            o.cause = format!("{key}:{:?}", w.region);
            o.value = 1.0;
            o.facts = vec!["air".into(), "wars".into()];
            o.max_age = DAY / 4;
            d.records.push(json!({"kind": "choose", "by": "lane:air", "phase": format!("{phase:?}"),
                "chose": {"id": id, "order": w.tool, "mission": w.mission, "state": w.state, "region": w.region, "wings": w.wings.len()},
                "why": w.why}));
            let bases_of_wings = w
                .wings
                .iter()
                .map(|n| (n.clone(), bases_now.get(n.as_str()).copied().unwrap_or(0)))
                .collect();
            self.sent.insert(
                id,
                Sent {
                    want: w,
                    hour,
                    bases: bases_of_wings,
                },
            );
            d.orders.push(o);
        }
        // a fault row per idle wing with its reason, once a game day per wing and reason
        for f in planned.faults {
            let k = format!("{}|{}|{}", f["wing"], f["row"], f["reason"]);
            if self.told.get(&k).is_none_or(|t| hour - t >= DAY) {
                self.told.insert(k, hour);
                d.records.push(match f.get("row") {
                    Some(row) => json!({"kind": "fault", "fault": "air_row_unreached", "by": "lane:air", "row": row, "reason": f["reason"]}),
                    None => json!({"kind": "fault", "fault": "air_wing_idle", "by": "lane:air", "wing": f["wing"], "reason": f["reason"]}),
                });
            }
        }
        self.told.retain(|_, t| hour - *t < DAY);
        // the day row: what flies, what stands, over which regions; and the war's first hour
        let war_start = phase == Phase::War && !self.war_seen;
        if phase == Phase::War {
            self.war_seen = true;
        }
        if war_start || self.day_row.is_none_or(|t| hour - t >= DAY) {
            self.day_row = Some(hour);
            let on: Vec<&Wing> = wings.iter().filter(|w| w.region.is_some()).collect();
            let idle: Vec<&str> = wings
                .iter()
                .filter(|w| w.standing_by && !w.attached && w.role.is_some())
                .map(|w| w.name.as_str())
                .collect();
            d.records.push(json!({"kind": if war_start { "air_war_hour0" } else { "air_day" }, "by": "lane:air",
                "phase": format!("{phase:?}"), "wings": wings.len(), "on_missions": on.len(),
                "attached": wings.iter().filter(|w| w.attached).count(),
                "training": wings.iter().filter(|w| w.training()).count(),
                "standing_by": wings.iter().filter(|w| w.standing_by).count(),
                // the training day: at the cap, not training with the reason, the fuel budget's inputs
                "at_cap": wings.iter().filter(|w| !w.training() && self.train_done.get(&w.name).is_some_and(|p| w.planes <= *p)).count(),
                "not_training": not_training.iter().map(|(n, why)| json!({"wing": n, "why": why})).collect::<Vec<_>>(),
                "training_fuel": budget.row,
                "idle_with_role": idle,
                "over_axis": on.iter().filter(|w| axis.iter().any(|a| Some(a.region) == w.region)).count(),
                "superiority_read": "hoi4_air_regions: the region window's bar, our / (our + enemy) power (not compared live)",
                "superiority": superiority_day(&axis, hold),
                "over_attacks": on.iter().filter(|w| axis.iter().any(|a| a.fight > 0 && Some(a.region) == w.region)).count(),
                "axis": axis.iter().map(|a| json!({"region": a.region, "target": a.target, "contact": a.contact, "fight": a.fight, "our_pct": a.our_pct,
                    "our_power": a.power.map(|p| p.0), "enemy_power": a.power.map(|p| p.1)})).collect::<Vec<_>>(),
                "operations": ops.iter().map(|o| o.id.clone()).collect::<Vec<_>>()}));
            if phase == Phase::War {
                if let Some(mut r) = support.take() {
                    r["kind"] = json!("air_front_support");
                    r["by"] = json!("lane:air");
                    d.records.push(r);
                }
            }
        }
        // a move or a verification is recorded the hour it happens, with its inputs
        if let (true, Some(mut r)) = (front_any, support) {
            r["kind"] = json!("air_front_support");
            r["by"] = json!("lane:air");
            d.records.push(r);
        }
        d
    }
}

/// Air missions without a land front (exec_air_sea.rs).
#[path = "exec_air_sea.rs"]
pub mod sea;

#[cfg(test)]
#[path = "exec_air_tests.rs"]
mod tests;
