//! PIECE 5: SCALE AND KINDS.
//! - Multi-axis offensives: an operation carries any number of axes, each with its own army
//!   group, armies and objectives (`operations[].axes` rows; [`super::ops::from_plan`]); army
//!   groups are made as the armies need them (alloc::structure, no cap of two).
//! - Supply-limited advance: an axis whose segments' supply falls below the operation's floor
//!   stops its plans and resumes above the floor plus a band ([`axis_wishes`]).
//! - Mud and winter from the game's weather data, never a calendar: an axis whose ground's
//!   expected attack factor (hoi4_weather, the map's weather tables and the weather_* static
//!   modifiers) is at or below `bad_ground` does not start and stops while it lasts
//!   ([`axis_wishes`], [`ground_ready`]).
//! - Combined sea operations ([`SeaOp`]): air superiority and sea control as gates, several
//!   landings at once onto ports, the build-up through the taken port, the break-out as the
//!   land axis of the same operation.
//! - Strategic redeployment: control.rs `Intent::Rail` when the allocation moves a force further
//!   than `rail_hops` (the direct order is a NEED to the bridge; a move stands in for it).
//! - Paratroopers ([`paradrops`]): optional, when the air over the target is ours and the target
//!   lies behind the enemy line.
//! - Port guards ([`port_guards`]): a reserve division on each own port the enemy can land on.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::control::{Intent, OpIntents};
use super::core_draft::{GameHour, Order};
use super::front::{FrontModel, Relation};
use super::ops::{Operation, Phase};
use super::world::{ProvId, StateId, World};

#[derive(Clone, Debug, PartialEq)]
pub struct TheatreParams {
    /// the expected army attack factor at or below which the ground is bad (mud: -0.4 attack on
    /// 1.20; snow likewise): the weather gate of plan_operation uses the same reading
    pub bad_ground: f64,
    pub supply_band: f64,
    /// air share over a landing or a drop zone that gates it
    pub air_gate: f64,
    /// own naval strength against the enemy's in the crossing's sea regions that gates a landing
    pub sea_gate: f64,
}

impl Default for TheatreParams {
    fn default() -> Self {
        TheatreParams {
            bad_ground: -0.3,
            supply_band: 0.1,
            air_gate: 0.6,
            sea_gate: 1.2,
        }
    }
}

/// The ground on an axis: the worst expected attack factor of its segments.
pub fn axis_ground(op: &Operation, axis: usize, m: &FrontModel) -> f64 {
    op.axes[axis]
        .from_states
        .iter()
        .flat_map(|s| m.by_state.get(s).into_iter().flatten())
        .filter(|i| op.enemies.contains(&m.segments[**i].tag))
        .map(|i| m.segments[*i].weather)
        .fold(0.0, f64::min)
}

/// May the operation start on this ground? (mud and winter from the weather read)
pub fn ground_ready(op: &Operation, m: &FrontModel, p: &TheatreParams) -> Result<(), String> {
    for k in 0..op.axes.len() {
        let g = axis_ground(op, k, m);
        if g <= p.bad_ground {
            return Err(format!(
                "axis {k}: expected attack factor {g:+.2} at or below {:+.2} (mud or snow)",
                p.bad_ground
            ));
        }
    }
    Ok(())
}

/// Per axis army wishes for supply and ground: army -> (execute, cause). An executing axis on bad
/// ground or short of supply stops; it resumes above the floor plus the band. `was` = the
/// armies' current executing flags.
pub fn axis_wishes(
    op: &Operation,
    m: &FrontModel,
    w: &World,
    p: &TheatreParams,
) -> BTreeMap<String, (bool, String)> {
    let mut out = BTreeMap::new();
    if !matches!(
        op.phase,
        Phase::Breakthrough | Phase::Exploit | Phase::Close
    ) {
        return out;
    }
    for (k, axis) in op.axes.iter().enumerate() {
        // the own states on the operation's attacked stretches (its enemies, across our border)
        let attacked: std::collections::BTreeSet<super::world::StateId> = m
            .segments
            .iter()
            .filter(|g| op.enemies.contains(&g.tag))
            .map(|g| g.own_state)
            .collect();
        let ground = axis_ground(op, k, m);
        // a bleeding axis stands (its border held) until something it stood on changed
        if let Some(h) = op.halted.get(&super::ops::axis_key(axis)) {
            for a in &axis.armies {
                out.insert(a.clone(), (false, format!("{}:axis{k}:halted: bleeding ({}); attacks again when its odds clear {:.2} with planning rebuilt, better supply, more or stronger divisions",
                    op.id, h.why, op.params.attack_line)));
            }
            continue;
        }
        for a in &axis.armies {
            let Some(&ai) = w.army_index.get(a) else {
                continue;
            };
            let executing = w.armies[ai].executing;
            // THE SUPPLY OF THE DIVISIONS THAT ATTACK (a live campaign stopped whole armies on
            // their mean, 0.44 under 0.50, while the divisions on the attacked stretch were
            // supplied; earlier, a per-state mean over the axis' starting states stopped six armies
            // reading 96 to 100%): the divisions in battle or standing on a stretch of the
            // operation's enemies, each by its supply need; with none there, the army's own mean
            let mean = |pick: &dyn Fn(&super::world::Div) -> bool| {
                let (sw, ww, n) = w.armies[ai]
                    .divs
                    .iter()
                    .map(|d| &w.divs[*d])
                    .filter(|d| d.read && pick(d))
                    .fold((0.0, 0.0, 0usize), |(s, n, c), d| {
                        let k = d.supply_need.filter(|x| *x > 0.0).unwrap_or(1.0);
                        (s + d.supply * k, n + k, c + 1)
                    });
                (ww > 0.0).then_some((sw / ww, n))
            };
            let front = mean(&|d| d.in_combat || d.state.is_some_and(|s| attacked.contains(&s)));
            let (supply, of, n) = match front {
                Some((x, n)) => (x, "the attacking divisions", n),
                None => mean(&|_| true).map_or((1.0, "no division read", 0), |(x, n)| {
                    (x, "army mean, none on the attacked stretch", n)
                }),
            };
            let floor = op.params.min_supply + if executing { 0.0 } else { p.supply_band };
            let (go, why) = if supply < floor {
                (false, format!("{}:axis{k}:supply {supply:.2} below {floor:.2} ({of}: {n} divisions); resumes at {:.2} or after a game day standing without refill", op.id, op.params.min_supply + p.supply_band))
            } else if ground <= p.bad_ground {
                (false, format!("{}:axis{k}:ground {ground:+.2}", op.id))
            } else {
                (true, format!("{}:axis{k}:advance", op.id))
            };
            out.insert(a.clone(), (go, why));
        }
    }
    out
}

/// The full supply read the supply picture is made from (`hoi4_supply` with division rows): the
/// lanes that judge supply request exactly this read, so the loop makes it once an hour for all.
pub const SUPPLY_READ: &str = "hoi4_supply";

/// The arguments of [`SUPPLY_READ`].
pub fn supply_read_args() -> Value {
    json!({"summary": false})
}

/// One own division as the supply read gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupplyDiv {
    pub id: String,
    pub army: Option<String>,
    pub province: Option<u32>,
    /// the game's supply status, received over need (1 = full)
    pub ratio: f64,
    /// the game's supply need a day (None unread)
    pub need: Option<f64>,
    pub in_combat: bool,
    /// the lowest equipment fill against its template (0..1; None unread)
    pub fill_min: Option<f64>,
    /// archetype -> equipment the division lacks against its template (need - have, > 0)
    pub short: BTreeMap<String, f64>,
}

/// THE SUPPLY PICTURE: the one supply assessment every military and economic decision reads
/// (the allocation's carry bound, the operation's stop and its recovery, the factories' and the
/// construction's answer to a shortfall). Everything in it is the game's own figure: the supply
/// a province receives (the flows of its hubs after range, terrain, railway level and
/// motorisation), the units' demand there, each division's supply status and need, the
/// equipment it lacks, and the defines the game judges supply by. Nothing here is a number of
/// our own: what is unread is None and named by the caller.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupplyPicture {
    /// province -> (supply received, demand of the units in it)
    pub provinces: BTreeMap<u32, (f64, f64)>,
    /// province -> the supply hubs whose flow reaches it (own hubs only)
    pub hubs: BTreeMap<u32, BTreeSet<u64>>,
    /// province -> its railway level
    pub railway: BTreeMap<u32, f64>,
    pub divs: Vec<SupplyDiv>,
    /// NDefines LOW_SUPPLY: the supply status under which the game counts a unit low on supply
    /// and its penalties grow
    pub low_supply: Option<f64>,
    /// NDefines SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST: the trucks one hub takes, fully motorised
    pub hub_truck_cost: Option<f64>,
    /// NDefines SUPPLY_HUB_FULL_MOTORIZATION_BONUS: the share a fully motorised hub adds to its flow
    pub motor_bonus: Option<f64>,
    /// province -> the ports whose flow reaches it
    pub ports: BTreeMap<u32, BTreeSet<u64>>,
    /// supply node -> (its province, the railway level there; None unread)
    pub nodes: BTreeMap<u64, (Option<u32>, Option<f64>)>,
    /// province -> its state (the game's figure, provinces read only)
    pub state_of: BTreeMap<u32, u32>,
}

/// What the supply of a set of provinces carries (see [`SupplyPicture::carries`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carry {
    pub provinces: usize,
    /// supply received and demanded there (the game's figures)
    pub supply: f64,
    pub demand: f64,
    /// the mean supply need of a division standing there (the game's figure)
    pub need_per_division: Option<f64>,
    /// the divisions standing there now
    pub divisions: usize,
    /// the divisions that supply keeps at or above the game's low-supply line; None = UNKNOWN
    pub carries: Option<usize>,
    /// why `carries` is UNKNOWN, or the assumption it was made on
    pub note: Option<String>,
}

impl Carry {
    pub fn row(&self) -> Value {
        json!({"provinces": self.provinces, "supply": self.supply, "demand": self.demand,
            "need_per_division": self.need_per_division, "divisions": self.divisions,
            "carries": self.carries.map_or(json!("UNKNOWN:supply_carry"), |c| json!(c)), "note": self.note})
    }
}

impl SupplyPicture {
    /// The picture from a full `hoi4_supply` read; None when the read carries no supply figures
    /// (the game rebuilding its supply map, or no division rows).
    pub fn of(read: &Value) -> Option<SupplyPicture> {
        if read["supply_available"] == json!(false) {
            return None;
        }
        let rows = read["divisions"].as_array()?;
        let u32_of = |v: &Value| v.as_u64().and_then(|x| u32::try_from(x).ok());
        let mut p = SupplyPicture {
            low_supply: read["defines"]["LOW_SUPPLY"]
                .as_f64()
                .filter(|v| *v > 0.0 && *v <= 1.0),
            hub_truck_cost: read["defines"]["SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST"]
                .as_f64()
                .filter(|v| *v >= 0.0),
            motor_bonus: read["defines"]["SUPPLY_HUB_FULL_MOTORIZATION_BONUS"]
                .as_f64()
                .filter(|v| *v >= 0.0),
            ..Default::default()
        };
        for n in read["supply_nodes"].as_array().into_iter().flatten() {
            let Some(id) = n["node"].as_u64() else {
                continue;
            };
            p.nodes
                .insert(id, (u32_of(&n["province_id"]), n["railway_level"].as_f64()));
        }
        for r in rows {
            let Some(id) = r["id"].as_str() else { continue };
            let ratio = r["supply_ratio"]
                .as_f64()
                .or_else(|| r["supply_percent"].as_f64().map(|x| x / 100.0));
            let Some(ratio) = ratio else { continue };
            let province = u32_of(&r["province_id"]);
            if let (Some(q), Some(s), Some(dm)) = (
                province,
                r["province_supply"].as_f64(),
                r["province_demand"].as_f64(),
            ) {
                p.provinces.insert(q, (s, dm));
            }
            let short = r["equipment"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let lack = e["need"].as_f64()? - e["have"].as_f64()?;
                    let a = e["archetype"].as_str()?;
                    (lack > 0.0).then(|| (a.to_string(), lack))
                })
                .collect();
            p.divs.push(SupplyDiv {
                id: id.to_string(),
                army: r["army"].as_str().map(str::to_string),
                province,
                ratio,
                need: r["supply_need"].as_f64().filter(|x| *x > 0.0),
                in_combat: r["in_combat"].as_bool().unwrap_or(false) || r["combat"].is_object(),
                fill_min: r["equipment_fill_min"].as_f64(),
                short,
            });
        }
        for q in read["provinces"].as_array().into_iter().flatten() {
            let Some(id) = u32_of(&q["province_id"]) else {
                continue;
            };
            if let (Some(s), Some(dm)) = (q["supply"].as_f64(), q["demand"].as_f64()) {
                p.provinces.insert(id, (s, dm));
            }
            let hubs: BTreeSet<u64> = q["flows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| f["node_kind"] == json!("hub"))
                .filter_map(|f| f["node"].as_u64())
                .collect();
            if !hubs.is_empty() {
                p.hubs.insert(id, hubs);
            }
            let ports: BTreeSet<u64> = q["flows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| f["node_kind"] == json!("port"))
                .filter_map(|f| f["node"].as_u64())
                .collect();
            if !ports.is_empty() {
                p.ports.insert(id, ports);
            }
            for f in q["flows"].as_array().into_iter().flatten() {
                if let (Some(n), Some(at)) = (f["node"].as_u64(), u32_of(&f["node_province"])) {
                    p.nodes.entry(n).or_insert((None, None)).0.get_or_insert(at);
                }
            }
            if let Some(s) = u32_of(&q["state_id"]) {
                p.state_of.insert(id, s);
            }
            if let Some(l) = q["railway_level"].as_f64() {
                p.railway.insert(id, l);
            }
        }
        Some(p)
    }

    /// The supply status under which a division counts as short (the game's LOW_SUPPLY); with
    /// the define unread, full supply (the note names it).
    pub fn low_line(&self) -> (f64, Option<&'static str>) {
        match self.low_supply {
            Some(l) => (l, None),
            None => (1.0, Some("LOW_SUPPLY unread: carried at full supply")),
        }
    }

    /// How many divisions the supply reaching `provinces` keeps at or above the game's low-supply
    /// line: their received supply over a division's need there at that line. UNKNOWN when no
    /// province or no division need is read (the caller counts it against more divisions).
    pub fn carries(&self, provinces: &BTreeSet<u32>) -> Carry {
        let mut c = Carry::default();
        for q in provinces {
            if let Some((s, dm)) = self.provinces.get(q) {
                c.provinces += 1;
                c.supply += s;
                c.demand += dm;
            }
        }
        let there: Vec<&SupplyDiv> = self
            .divs
            .iter()
            .filter(|d| d.province.is_some_and(|q| provinces.contains(&q)))
            .collect();
        c.divisions = there.len();
        let needs: Vec<f64> = there.iter().filter_map(|d| d.need).collect();
        c.need_per_division =
            (!needs.is_empty()).then(|| needs.iter().sum::<f64>() / needs.len() as f64);
        let (low, assumed) = self.low_line();
        match (c.provinces, c.need_per_division) {
            (0, _) => c.note = Some("no supply read for these provinces".into()),
            (_, None) => c.note = Some("no division need read there".into()),
            (_, Some(n)) => {
                c.carries = Some((c.supply / (n * low)).floor().max(0.0) as usize);
                c.note = assumed.map(str::to_string);
            }
        }
        c
    }

    /// The armies with a division in battle: the forces the running operations use now.
    pub fn fighting_armies(&self) -> BTreeSet<String> {
        self.divs
            .iter()
            .filter(|d| d.in_combat)
            .filter_map(|d| d.army.clone())
            .collect()
    }

    /// The divisions of `armies` below the game's low-supply line.
    pub fn starving<'a>(
        &'a self,
        armies: &'a BTreeSet<String>,
    ) -> impl Iterator<Item = &'a SupplyDiv> + 'a {
        let low = self.low_line().0;
        self.divs
            .iter()
            .filter(move |d| d.army.as_ref().is_some_and(|a| armies.contains(a)) && d.ratio < low)
    }

    /// The supply hubs that feed the provinces where `armies` stand below the low-supply line.
    pub fn starving_hubs(&self, armies: &BTreeSet<String>) -> BTreeSet<u64> {
        self.starving(armies)
            .filter_map(|d| d.province)
            .filter_map(|q| self.hubs.get(&q))
            .flatten()
            .copied()
            .collect()
    }
}

/// THE ALLOCATION'S SEAM: what an axis can carry before divisions are committed to it, from the
/// one supply picture. `carry` bounds the divisions (more than the supply reaching the axis' own
/// provinces keeps at the game's low-supply line is a starved offensive); the country's fuel
/// (`hoi4_resources` fuel stock over capacity) and the lowest equipment fill of the divisions
/// standing there are inputs the attack weighs. An unread input is named in `unknown` and counts
/// against committing more divisions: `bound` is then the divisions standing there now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisBound {
    pub carry: Carry,
    pub fuel_ratio: Option<f64>,
    pub fill_min: Option<f64>,
    /// the most divisions the axis receives
    pub bound: usize,
    pub unknown: Vec<String>,
}

impl AxisBound {
    pub fn row(&self) -> Value {
        json!({"carry": self.carry.row(), "fuel_ratio": self.fuel_ratio.map_or(json!("UNKNOWN:fuel"), |f| json!(f)),
            "equipment_fill_min": self.fill_min.map_or(json!("UNKNOWN:equipment_fill"), |f| json!(f)),
            "bound": self.bound, "unknown": self.unknown})
    }
}

/// The country's fuel stock over its capacity (`hoi4_resources` fuel), None unread.
pub fn fuel_ratio(resources: Option<&Value>) -> Option<f64> {
    resources
        .and_then(|r| r["fuel"]["ratio"].as_f64())
        .filter(|f| f.is_finite())
}

/// The bound of an axis whose own provinces (where its divisions stand) are `provinces`
/// ([`AxisBound`]). Pure.
pub fn axis_bound(
    p: Option<&SupplyPicture>,
    provinces: &BTreeSet<u32>,
    resources: Option<&Value>,
) -> AxisBound {
    let mut b = AxisBound {
        fuel_ratio: fuel_ratio(resources),
        ..Default::default()
    };
    if b.fuel_ratio.is_none() {
        b.unknown.push("fuel: hoi4_resources unread".into());
    }
    let Some(p) = p else {
        b.unknown
            .push("supply: the full hoi4_supply read is absent".into());
        return b;
    };
    b.carry = p.carries(provinces);
    let there = p
        .divs
        .iter()
        .filter(|d| d.province.is_some_and(|q| provinces.contains(&q)));
    b.fill_min = there.filter_map(|d| d.fill_min).reduce(f64::min);
    b.bound = match b.carry.carries {
        Some(c) => c,
        None => {
            b.unknown.push(format!(
                "supply carry: {}",
                b.carry.note.clone().unwrap_or_default()
            ));
            b.carry.divisions
        }
    };
    b
}

/// THE OPERATIONS' SHORTFALL: what the forces the running operations use lack, as one row the
/// economy must answer. Per equipment archetype the units the fighting armies' divisions lack
/// against their templates; trucks: the hubs feeding their starving provinces at full
/// motorisation (the game's truck cost per hub; UNKNOWN unread). Pure.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpsShortfall {
    pub armies: BTreeSet<String>,
    /// archetype -> (units lacking, divisions lacking it)
    pub equipment: BTreeMap<String, (f64, usize)>,
    /// divisions of the fighting armies below the low-supply line, of all their divisions
    pub starving: usize,
    pub divisions: usize,
    pub hubs: BTreeSet<u64>,
    /// trucks the starving hubs take at full motorisation (None: cost unread or no hub)
    pub hub_trucks: Option<f64>,
    pub unknown: Vec<String>,
}

/// The truck archetype the game motorises hubs with.
pub const TRUCKS: &str = "motorized_equipment";

impl OpsShortfall {
    pub fn of(p: &SupplyPicture) -> OpsShortfall {
        let armies = p.fighting_armies();
        let mut s = OpsShortfall {
            armies: armies.clone(),
            ..Default::default()
        };
        for d in p
            .divs
            .iter()
            .filter(|d| d.army.as_ref().is_some_and(|a| armies.contains(a)))
        {
            s.divisions += 1;
            for (a, lack) in &d.short {
                let e = s.equipment.entry(a.clone()).or_insert((0.0, 0));
                e.0 += lack;
                e.1 += 1;
            }
        }
        s.starving = p.starving(&armies).count();
        s.hubs = p.starving_hubs(&armies);
        if !s.hubs.is_empty() {
            match p.hub_truck_cost {
                Some(c) => s.hub_trucks = Some(c * s.hubs.len() as f64),
                None => s.unknown.push("SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST unread: the hubs' truck need is UNKNOWN".into()),
            }
        }
        if p.low_supply.is_none() {
            s.unknown
                .push("LOW_SUPPLY unread: starving judged at full supply".into());
        }
        s
    }

    /// BEFORE THE WAR: what the war's forces need of trucks by the declaration, from the same
    /// picture. Before it the read assigns no axis: the forces are every army of the read (the
    /// unit layer screens the border of a war due, so the hubs feeding where they stand are the
    /// axes' first hubs; named in `unknown`); the trucks are what their divisions lack plus the
    /// full motorisation of those hubs (the game's truck cost per hub; unread: UNKNOWN, not
    /// counted); `starving` counts the divisions those hubs feed (what a truck there serves).
    pub fn before_war(p: &SupplyPicture) -> OpsShortfall {
        let armies: BTreeSet<String> = p.divs.iter().filter_map(|d| d.army.clone()).collect();
        let mut s = OpsShortfall {
            armies,
            ..Default::default()
        };
        for d in p.divs.iter().filter(|d| d.army.is_some()) {
            s.divisions += 1;
            if let Some(lack) = d.short.get(TRUCKS) {
                let e = s.equipment.entry(TRUCKS.to_string()).or_insert((0.0, 0));
                e.0 += lack;
                e.1 += 1;
            }
            if let Some(h) = d.province.and_then(|q| p.hubs.get(&q)) {
                s.starving += 1;
                s.hubs.extend(h.iter().copied());
            }
        }
        if !s.hubs.is_empty() {
            match p.hub_truck_cost {
                Some(c) => s.hub_trucks = Some(c * s.hubs.len() as f64),
                None => s.unknown.push("SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST unread: the hubs' truck need is UNKNOWN".into()),
            }
        }
        s.unknown.push("before the war no axis is assigned: the hubs feeding where every army stands (the screened borders)".into());
        s
    }

    /// What the running operations need of one archetype (the units lacking, trucks with the
    /// hubs' motorisation).
    pub fn need_of(&self, archetype: &str) -> f64 {
        let lack = self.equipment.get(archetype).map_or(0.0, |e| e.0);
        lack + if archetype == TRUCKS {
            self.hub_trucks.unwrap_or(0.0)
        } else {
            0.0
        }
    }

    /// The fighting divisions a factory on one archetype serves: those lacking it; for trucks
    /// also the starving divisions the hubs' motorisation feeds, at most every fighting division.
    pub fn serves(&self, archetype: &str) -> usize {
        let lacking = self.equipment.get(archetype).map_or(0, |e| e.1);
        if archetype == TRUCKS && self.hub_trucks.is_some_and(|t| t > 0.0) {
            (lacking + self.starving).min(self.divisions)
        } else {
            lacking
        }
    }

    /// The archetypes the operations name.
    pub fn named(&self) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = self.equipment.keys().cloned().collect();
        if self.hub_trucks.is_some_and(|t| t > 0.0) {
            out.insert(TRUCKS.to_string());
        }
        out
    }

    pub fn row(&self, hour: GameHour) -> Value {
        json!({"kind": "military_shortfall", "by": "theatre:supply", "hour": hour,
            "inputs": {"armies": self.armies, "divisions": self.divisions, "starving": self.starving,
                "hubs": self.hubs, "hub_trucks": self.hub_trucks.map_or(json!("UNKNOWN:hub_trucks"), |t| json!(t)),
                "unknown": self.unknown},
            "equipment": self.equipment.iter().map(|(a, (n, k))| json!({"archetype": a, "lacking": n, "divisions": k})).collect::<Vec<_>>(),
            "why": format!("{} fighting armies, {} divisions ({} below the game's low-supply line): the economy answers each named shortfall",
                self.armies.len(), self.divisions, self.starving)})
    }
}

/// The top of the game's army motorisation setting (hoi4_army_motorization: 0 none, 1 partial,
/// 2 full); a level's truck cost is the full cost over this.
pub const MOTOR_FULL: u64 = 2;

/// One army of a running operation as the supply picture sees it: the supply of the divisions
/// that attack (in battle; with none in battle, all its divisions read), each weighted by its
/// supply need as the stop judges it, where they stand, the hubs feeding its starving divisions,
/// the supply those provinces receive, and what the supply where it stands carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArmySupply {
    pub army: String,
    /// None: no division of the army in the read (UNKNOWN)
    pub supply: Option<f64>,
    pub of: &'static str,
    pub divisions: usize,
    pub provinces: BTreeSet<u32>,
    pub starving_provinces: BTreeSet<u32>,
    pub hubs: BTreeSet<u64>,
    /// supply received at the starving provinces (the game's figure), the effect a lever must move
    pub received: f64,
    pub carry: Carry,
}

impl ArmySupply {
    pub fn row(&self) -> Value {
        json!({"army": self.army, "supply": self.supply.map_or(json!("UNKNOWN:supply"), |s| json!(s)), "of": self.of,
            "divisions": self.divisions, "starving_provinces": self.starving_provinces, "hubs": self.hubs,
            "received": self.received, "carry": self.carry.row()})
    }
}

impl SupplyPicture {
    /// The army `army` read ([`ArmySupply`]).
    pub fn army(&self, army: &str) -> ArmySupply {
        let mine: Vec<&SupplyDiv> = self
            .divs
            .iter()
            .filter(|d| d.army.as_deref() == Some(army))
            .collect();
        let weighted = |pick: &dyn Fn(&SupplyDiv) -> bool| {
            let (s, n) = mine
                .iter()
                .filter(|d| pick(d))
                .fold((0.0, 0.0), |(s, n), d| {
                    let k = d.need.unwrap_or(1.0);
                    (s + d.ratio * k, n + k)
                });
            (n > 0.0).then_some(s / n)
        };
        let (supply, of) = match weighted(&|d| d.in_combat) {
            Some(s) => (Some(s), "the attacking divisions"),
            None => (weighted(&|_| true), "the army's divisions, none in battle"),
        };
        let low = self.low_line().0;
        let provinces: BTreeSet<u32> = mine.iter().filter_map(|d| d.province).collect();
        let starving_provinces: BTreeSet<u32> = mine
            .iter()
            .filter(|d| d.ratio < low)
            .filter_map(|d| d.province)
            .collect();
        let hubs = starving_provinces
            .iter()
            .filter_map(|q| self.hubs.get(q))
            .flatten()
            .copied()
            .collect();
        let received = starving_provinces
            .iter()
            .filter_map(|q| self.provinces.get(q))
            .map(|(s, _)| s)
            .sum();
        ArmySupply {
            army: army.to_string(),
            supply,
            of,
            divisions: mine.len(),
            carry: self.carries(&provinces),
            provinces,
            starving_provinces,
            hubs,
            received,
        }
    }
}

/// A lever of the supply recovery, in the order it is pulled.
#[derive(Clone, Debug, PartialEq)]
pub enum Lever {
    /// raise the army's hub motorisation one level: the trucks it takes from the free stock
    Motorize {
        from: u64,
        to: u64,
        trucks: f64,
        free: f64,
    },
    /// the raise waits for trucks: the factories answer the starving hubs' trucks (military_shortfall)
    TrucksShort { need: f64, free: f64 },
    /// the axis holds more divisions than the supply where it stands carries: the allocation's
    /// bound (axis_bound) takes it down to `carry`
    Thin { carry: usize, divisions: usize },
    /// another army of the operation stands where the supply carries more than it holds: the
    /// main effort belongs there
    Shift { to: String, spare: usize },
}

impl Lever {
    pub fn kind(&self) -> &'static str {
        match self {
            Lever::Motorize { .. } => "motorize",
            Lever::TrucksShort { .. } => "trucks_short",
            Lever::Thin { .. } => "thin",
            Lever::Shift { .. } => "shift",
        }
    }
    pub fn row(&self) -> Value {
        match self {
            Lever::Motorize {
                from,
                to,
                trucks,
                free,
            } => {
                json!({"lever": "motorize", "from": from, "to": to, "trucks": trucks, "free_trucks": free})
            }
            Lever::TrucksShort { need, free } => {
                json!({"lever": "trucks_short", "need": need, "free_trucks": free,
                "answered_by": "factories: military_shortfall hub_trucks (the starving hubs' trucks are drawn first)"})
            }
            Lever::Thin { carry, divisions } => {
                json!({"lever": "thin", "carry": carry, "divisions": divisions,
                "applied_by": "the allocation's axis_bound (exec_units/alloc.rs)"})
            }
            Lever::Shift { to, spare } => json!({"lever": "shift", "to": to, "spare": spare,
                "applied_by": "the allocation's main effort (exec_units/alloc.rs)"}),
        }
    }
}

/// The levers that apply to a starving army today, in order: motorisation when its hubs feed the
/// starving provinces and the free trucks (the stock less what the fighting divisions lack) cover
/// one level; else the trucks it waits for; the axis thinned to its carry; the main effort to the
/// operation's army whose supply carries the most spare divisions. `motor_spent`: a raise was
/// pulled without moving the supply received (or refused): the next levers stand alone. Every
/// unread input is named in the second list and pulls no lever that rests on it. Pure.
pub fn recovery_levers(
    p: &SupplyPicture,
    a: &ArmySupply,
    level: Option<u64>,
    truck_stock: Option<f64>,
    truck_lack: f64,
    motor_spent: bool,
    others: &[ArmySupply],
) -> (Vec<Lever>, Vec<String>) {
    let mut out = Vec::new();
    let mut unknown = Vec::new();
    if !motor_spent {
        match (level, p.hub_truck_cost, truck_stock) {
            (None, _, _) => unknown.push("motorization: the army's level unread".into()),
            (Some(l), _, _) if l >= MOTOR_FULL => {}
            _ if a.hubs.is_empty() => unknown.push("motorization: no own hub's flow reaches the starving provinces (a hub or railway is the answer)".into()),
            (_, None, _) => unknown.push("motorization: SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST unread".into()),
            (_, _, None) => unknown.push("motorization: the truck stock unread".into()),
            (Some(l), Some(c), Some(s)) => {
                let trucks = c * a.hubs.len() as f64 / MOTOR_FULL as f64;
                let free = (s - truck_lack).max(0.0);
                out.push(if free >= trucks {
                    Lever::Motorize { from: l, to: l + 1, trucks, free }
                } else {
                    Lever::TrucksShort { need: trucks - free, free }
                });
            }
        }
    }
    match a.carry.carries {
        Some(c) if c < a.carry.divisions => out.push(Lever::Thin {
            carry: c,
            divisions: a.carry.divisions,
        }),
        Some(_) => {}
        None => unknown.push(format!(
            "carry: {}",
            a.carry.note.clone().unwrap_or_default()
        )),
    }
    if let Some((to, spare)) = others
        .iter()
        .filter(|o| o.army != a.army)
        .filter_map(|o| {
            o.carry
                .carries
                .map(|c| (o.army.clone(), c.saturating_sub(o.carry.divisions)))
        })
        .filter(|(_, s)| *s > 0)
        .max_by_key(|(_, s)| *s)
    {
        out.push(Lever::Shift { to, spare });
    }
    (out, unknown)
}

/// Why an army's starving divisions starve, from the one supply picture: `distance` (no own
/// hub's or port's flow reaches where they stand), `port` (only a port's flow reaches),
/// `cut_line` (a feeding hub stands on railway level 0: cut or never joined), `hub_capacity`
/// (the feeding hubs' flow reaches and falls short of the demand), `none` (nothing starves).
/// `deficit` is the demand over the supply received at the starving provinces (the game's
/// figures); `target` the province a railway goes to (the feeding hub's, else the starving
/// province short the most). Railway damage is not in the read: it is named, never assumed. Pure.
#[derive(Clone, Debug, PartialEq)]
pub struct SupplyCause {
    pub cause: &'static str,
    pub deficit: f64,
    /// the lowest railway level at a feeding hub (None unread or no hub)
    pub hub_rail: Option<f64>,
    pub target: Option<u32>,
    pub unknown: Vec<String>,
}

impl SupplyCause {
    pub fn row(&self) -> Value {
        json!({"cause": self.cause, "deficit": self.deficit, "hub_rail": self.hub_rail.map_or(json!("UNKNOWN:hub_railway_level"), |r| json!(r)),
            "target": self.target, "unknown": self.unknown})
    }
}

pub fn supply_cause(p: &SupplyPicture, a: &ArmySupply) -> SupplyCause {
    let mut unknown = vec!["railway damage and cut lines: not in the supply read (railway level 0 at a feeding hub is read as cut)".to_string()];
    let short = |q: &u32| p.provinces.get(q).map(|(s, dm)| (dm - s).max(0.0));
    let deficit: f64 = a.starving_provinces.iter().filter_map(short).sum();
    let worst = a
        .starving_provinces
        .iter()
        .copied()
        .max_by(|x, y| short(x).unwrap_or(0.0).total_cmp(&short(y).unwrap_or(0.0)));
    if a.starving_provinces.is_empty() {
        return SupplyCause {
            cause: "none",
            deficit,
            hub_rail: None,
            target: None,
            unknown: Vec::new(),
        };
    }
    let unreached: Vec<u32> = a
        .starving_provinces
        .iter()
        .copied()
        .filter(|q| !p.hubs.contains_key(q))
        .collect();
    if !unreached.is_empty() {
        let cause = if unreached.iter().all(|q| p.ports.contains_key(q)) {
            "port"
        } else {
            "distance"
        };
        let target = unreached
            .iter()
            .copied()
            .max_by(|x, y| short(x).unwrap_or(0.0).total_cmp(&short(y).unwrap_or(0.0)));
        return SupplyCause {
            cause,
            deficit,
            hub_rail: None,
            target,
            unknown,
        };
    }
    // the feeding hub on the lowest railway: a railway there raises what reaches the hub
    let hub = a
        .hubs
        .iter()
        .filter_map(|h| p.nodes.get(h).map(|n| (h, *n)))
        .min_by(|x, y| {
            x.1 .1
                .unwrap_or(f64::MAX)
                .total_cmp(&y.1 .1.unwrap_or(f64::MAX))
        });
    let hub_rail = hub.and_then(|(_, (_, r))| r);
    if hub_rail.is_none() {
        unknown.push("hub railway level: no supply_nodes row for the feeding hubs".into());
    }
    let target = hub.and_then(|(_, (q, _))| q).or(worst);
    let cause = if hub_rail.is_some_and(|r| r <= 0.0) {
        "cut_line"
    } else {
        "hub_capacity"
    };
    SupplyCause {
        cause,
        deficit,
        hub_rail,
        target,
        unknown,
    }
}

/// One corrective action for a starving army, with what it is expected to give: `gain` the
/// supply a day it brings to the starving provinces, `cost` what it takes (trucks), `days` its
/// time to effect. UNKNOWN (None) counts against it: it ranks after every action whose figures
/// are read, and an action is only `orderable` when the runtime can send it now.
#[derive(Clone, Debug, PartialEq)]
pub struct SupplyAction {
    pub action: &'static str,
    pub gain: Option<f64>,
    pub cost: Option<f64>,
    pub days: Option<f64>,
    pub orderable: bool,
    /// the railway's target province
    pub province: Option<u32>,
    pub why: String,
}

impl SupplyAction {
    /// gain a day of time to effect (None: an input unread)
    pub fn score(&self) -> Option<f64> {
        Some(self.gain? / self.days?.max(1.0))
    }
    pub fn row(&self) -> Value {
        json!({"action": self.action, "gain": self.gain.map_or(json!("UNKNOWN:gain"), |g| json!(g)),
            "cost": self.cost.map_or(json!("UNKNOWN:cost"), |c| json!(c)), "days": self.days.map_or(json!("UNKNOWN:days_to_effect"), |d| json!(d)),
            "score": self.score(), "orderable": self.orderable, "province": self.province, "why": self.why})
    }
    /// It acts inside the operation: orderable, its time to effect read and within `days_left`.
    pub fn helps_within(&self, days_left: Option<f64>) -> bool {
        self.orderable && matches!((self.days, days_left), (Some(d), Some(l)) if d <= l)
    }
}

/// The corrective actions for a starving army ranked by gain a day of time to effect (cost breaks
/// ties; unread figures last): a hub motorisation level (from the levers: one day to effect, the
/// game's full-motorisation bonus over the levels, bounded by the deficit), a railway to the
/// feeding hub or toward the starving divisions (its build time is not in any read: UNKNOWN,
/// ranked last, sent when nothing faster acts; once per province a recovery), a new hub (sent
/// only when its time to effect is read inside the operation's remaining days: never on an
/// unread one). `rail_tried`: provinces a railway was already sent to. Pure.
pub fn rank_supply_actions(
    p: &SupplyPicture,
    a: &ArmySupply,
    cause: &SupplyCause,
    levers: &[Lever],
    rail_tried: &BTreeSet<u32>,
    days_left: Option<f64>,
) -> (Vec<SupplyAction>, Vec<String>) {
    let mut out = Vec::new();
    let mut unknown = vec![
        "supply priority: the runtime sends no order that sets an army's supply priority"
            .to_string(),
    ];
    if days_left.is_none() {
        unknown.push("operation deadline unread: no action counts as acting inside it".into());
    }
    for lv in levers {
        match lv {
            Lever::Motorize {
                from, to, trucks, ..
            } => {
                let gain = match p.motor_bonus {
                    Some(b) => Some((a.received * b / MOTOR_FULL as f64).min(cause.deficit)),
                    None => {
                        unknown.push("motorization gain: SUPPLY_HUB_FULL_MOTORIZATION_BONUS unread (the deficit stands for it)".into());
                        Some(cause.deficit)
                    }
                };
                out.push(SupplyAction { action: "motorize", gain, cost: Some(*trucks), days: Some(1.0), orderable: true, province: None,
                    why: format!("hub motorisation {from} -> {to}: the trucks are free, the effect is read the next day") });
            }
            Lever::TrucksShort { need, .. } => out.push(SupplyAction {
                action: "motorize",
                gain: None,
                cost: Some(*need),
                days: None,
                orderable: false,
                province: None,
                why: format!(
                    "waits for {need:.0} trucks: the factories answer the starving hubs' trucks"
                ),
            }),
            _ => {}
        }
    }
    if cause.cause != "none" {
        match cause.target {
            Some(q) if !rail_tried.contains(&q) => out.push(SupplyAction { action: "rail", gain: Some(cause.deficit), cost: None, days: None, orderable: true,
                province: Some(q), why: format!("{}: a railway to province {q} (railway cost and build days are not in any read)", cause.cause) }),
            Some(q) => unknown.push(format!("rail: a railway to province {q} was already sent in this recovery")),
            None => unknown.push("rail: no target province read".into()),
        }
        if matches!(cause.cause, "distance" | "port") {
            out.push(SupplyAction { action: "hub", gain: Some(cause.deficit), cost: None, days: None, orderable: false, province: cause.target,
                why: format!("a new hub: its build days are unread, so it is never shown inside the operation's {} days",
                    days_left.map_or("UNKNOWN".to_string(), |d| format!("{d:.1}"))) });
        }
    }
    out.sort_by(|x, y| {
        y.orderable
            .cmp(&x.orderable)
            .then(
                y.score()
                    .unwrap_or(-1.0)
                    .total_cmp(&x.score().unwrap_or(-1.0)),
            )
            .then(
                x.cost
                    .unwrap_or(f64::MAX)
                    .total_cmp(&y.cost.unwrap_or(f64::MAX)),
            )
    });
    (out, unknown)
}

/// The supply each candidate axis of an operation reaches (the closing arm and the allocation pick
/// the axis its supply carries instead of holding): per own state the operation attacks from (its
/// border), what the supply received in its provinces carries at the game's low-supply line.
/// A state with no province read is UNKNOWN (carries none). Pure.
pub fn axis_supply(p: &SupplyPicture, op: &str, border: &BTreeSet<u32>) -> Vec<Value> {
    border
        .iter()
        .map(|s| {
            let provinces: BTreeSet<u32> = p.state_of.iter().filter(|(_, st)| *st == s).map(|(q, _)| *q).collect();
            let c = p.carries(&provinces);
            json!({"op": op, "from_state": s, "carries": c.carries.map_or(json!("UNKNOWN:supply_carry"), |x| json!(x)),
                "spare": c.carries.map(|x| x as i64 - c.divisions as i64), "carry": c.row()})
        })
        .collect()
}

/// A combined sea operation's inputs beyond the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeaOp {
    /// (landing army, departure own state, beach state, port province aimed at)
    pub landings: Vec<(String, StateId, StateId, Option<ProvId>)>,
    /// armies that follow through a taken port
    pub follow: Vec<String>,
    /// fallback sea gate when hoi4_invasion_gates is not read: own / enemy naval strength in the
    /// crossing's regions (planned or read)
    pub sea_ratio: Option<f64>,
    /// air share over the beaches (read or planned)
    pub air_share: Option<f64>,
    /// preparation days the plan wants done before a launch (the game's need is not read:
    /// hoi4_invasion_gates `preparation_days_needed` is null)
    pub prep_days: Option<f64>,
    pub drawn: bool,
    pub launched: bool,
}

impl SeaOp {
    /// From a plan row's `sea` object: {landings: [{army, from_state, state, province}],
    /// follow: [army], sea_ratio, air_share, prep_days}.
    pub fn from_row(row: &Value) -> SeaOp {
        let s = &row["sea"];
        SeaOp {
            landings: s["landings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| {
                    Some((
                        l["army"].as_str()?.to_string(),
                        l["from_state"].as_u64()? as u32,
                        l["state"].as_u64()? as u32,
                        l["province"].as_u64().map(|p| p as u32),
                    ))
                })
                .collect(),
            follow: s["follow"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().map(str::to_string))
                .collect(),
            sea_ratio: s["sea_ratio"].as_f64(),
            air_share: s["air_share"].as_f64(),
            prep_days: s["prep_days"].as_f64(),
            drawn: false,
            launched: false,
        }
    }

    /// The gates: air superiority over the beaches, and the game's own readiness test for every
    /// drawn invasion (hoi4_invasion_gates: `can_transfer` = every division at the source, every
    /// sea region of the path controlled by our side, no blocked strait) with the plan's
    /// preparation days; without that read, the planned sea ratio. Unread = closed.
    pub fn gates(&self, w: &World, inv: Option<&Value>, p: &TheatreParams) -> Result<(), String> {
        let air = self.air_share.or_else(|| {
            let v: Vec<f64> = self
                .landings
                .iter()
                .filter_map(|l| w.air_share.get(&l.2).copied())
                .collect();
            (!v.is_empty()).then(|| v.iter().copied().fold(1.0, f64::min))
        });
        match air {
            Some(a) if a >= p.air_gate => {}
            Some(a) => {
                return Err(format!(
                    "air over the beaches {a:.2} below {:.2}",
                    p.air_gate
                ))
            }
            None => return Err("air over the beaches unread".into()),
        }
        if let Some(rows) = inv.and_then(|b| {
            b["orders"]
                .as_array()
                .or(b["invasions"].as_array())
                .or(b.as_array())
        }) {
            let aimed: Vec<ProvId> = self.landings.iter().filter_map(|l| l.3).collect();
            let mine: Vec<&Value> = rows
                .iter()
                .filter(|r| {
                    aimed.is_empty()
                        || r["landing_province"]
                            .as_u64()
                            .is_some_and(|x| aimed.contains(&(x as u32)))
                })
                .collect();
            if mine.len() < self.landings.len() {
                return Err(format!(
                    "{} of {} invasion orders drawn",
                    mine.len(),
                    self.landings.len()
                ));
            }
            if let Some(r) = mine.iter().find(|r| r["can_transfer"] != json!(true)) {
                return Err(format!("invasion order {} cannot transfer yet (the game's own test: divisions at the source, sea control, straits)", r["id"]));
            }
            if let Some(need) = self.prep_days {
                if let Some(r) = mine
                    .iter()
                    .find(|r| r["preparation_days_done"].as_f64().unwrap_or(0.0) < need)
                {
                    return Err(format!(
                        "invasion order {} prepared {} of {need} days",
                        r["id"], r["preparation_days_done"]
                    ));
                }
            }
            return Ok(());
        }
        match self.sea_ratio {
            Some(r) if r >= p.sea_gate => Ok(()),
            Some(r) => Err(format!(
                "sea strength ratio {r:.2} below {:.2} (invasion gates unread)",
                p.sea_gate
            )),
            None => Err(
                "sea control unread (hoi4_invasion_gates and the plan's sea ratio both absent)"
                    .into(),
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn order(
        op_id: &str,
        hour: GameHour,
        what: &str,
        army: &str,
        tool: &str,
        args: Value,
        cause: String,
        value: f64,
    ) -> Order {
        Order {
            id: format!("u:{hour}:sea:{op_id}:{what}:{army}"),
            lane: super::control::LANE,
            tool: tool.into(),
            args,
            objects: vec![format!("army:{army}")],
            cause,
            value,
            expect: None,
            undoes: Vec::new(),
        }
    }

    /// Draw every landing once (preparation starts with the drawing); launch every landing army in
    /// the same hour when `launch` (the operation reached its attack) and the gates are open; then
    /// the build-up: follow armies move to the first beach that is ours.
    pub fn orders(
        &mut self,
        op_id: &str,
        w: &World,
        inv: Option<&Value>,
        p: &TheatreParams,
        launch: bool,
        hour: GameHour,
    ) -> (Vec<Order>, Option<String>) {
        let mut out = Vec::new();
        if !self.drawn {
            for (army, from, state, prov) in &self.landings {
                if !w.army_index.contains_key(army) {
                    continue;
                }
                let mut args = json!({"army": army, "state_id": state, "source_state_id": from});
                if let Some(pr) = prov {
                    args["target_province"] = json!(pr);
                }
                out.push(Self::order(
                    op_id,
                    hour,
                    "draw",
                    army,
                    "hoi4_naval_invasion",
                    args,
                    format!("{op_id}:draw:{state}"),
                    4.0,
                ));
            }
            self.drawn = true;
            return (out, Some("invasions drawn; preparation runs".into()));
        }
        if !self.launched {
            if let Err(why) = self.gates(w, inv, p) {
                return (out, Some(why));
            }
            if !launch {
                return (
                    out,
                    Some("gates open; the operation has not reached its attack".into()),
                );
            }
            for (army, _, state, _) in &self.landings {
                if w.army_index.contains_key(army) {
                    out.push(Self::order(
                        op_id,
                        hour,
                        "launch",
                        army,
                        "hoi4_army_plan",
                        json!({"army": army, "execute": true}),
                        format!("{op_id}:landing:{state}"),
                        5.0,
                    ));
                }
            }
            self.launched = true;
            return (out, None);
        }
        // build-up: a beach that is ours takes the follow armies
        let held: Vec<&(String, StateId, StateId, Option<ProvId>)> =
            self.landings.iter().filter(|l| w.is_own(l.2)).collect();
        if let Some(beach) = held.first() {
            for f in &self.follow {
                let Some(&fi) = w.army_index.get(f) else {
                    continue;
                };
                if w.armies[fi].divs.is_empty() {
                    continue;
                }
                let ids: Vec<String> = w.armies[fi]
                    .divs
                    .iter()
                    .map(|i| w.divs[*i].id.clone())
                    .take(24)
                    .collect();
                let to = beach
                    .3
                    .or_else(|| w.state_provs.get(&beach.2).and_then(|v| v.first().copied()))
                    .unwrap_or(0);
                out.push(Self::order(op_id, hour, "follow", f, "hoi4_army_move",
                    json!({"army": f, "divisions": ids, "state_id": w.state_of_prov(to).unwrap_or(beach.2), "province_id": to, "hold": true}), format!("{op_id}:build_up:{}", beach.2), 3.0));
            }
        }
        (out, None)
    }

    /// Is the wave ready? (the lane folds it into the operation's execute condition)
    pub fn ready(&self, w: &World, inv: Option<&Value>, p: &TheatreParams) -> bool {
        self.drawn && self.gates(w, inv, p).is_ok()
    }
}

/// Own ports the enemy can land on, each with one reserve division as a guard. A port is an own
/// coastal province of a state on a hostile coast: the plan names coasts (`units.guard_coasts`:
/// [state]) or, without a row, the own coastal states of the threatened list. Guards come from
/// the reserve nearest first and stay (one order each, never re-sent: control's ledger).
pub fn port_guards(w: &World, m: &FrontModel, reserve: &[String], plan: &Value) -> OpIntents {
    let mut coasts: BTreeSet<StateId> = plan["units"]["guard_coasts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_u64().map(|x| x as u32))
        .collect();
    if coasts.is_empty() {
        // the enemy reader's coasts where the force that could land outnumbers what stands there:
        // its expectation, or its worst case where the reserve could not get there inside the
        // estimate's horizon (the same rule as the land segments)
        for (s, &(exp, worst, horizon)) in &w.coast_threat {
            let here = w.divs.iter().filter(|d| d.state == Some(*s)).count() as f64;
            let reserve_h = w.reserve_state.and_then(|r| w.reserve_hours(r, *s));
            let force = match reserve_h {
                Some(t) if t < horizon as f64 => exp,
                _ => worst,
            };
            if force > here {
                coasts.insert(*s);
            }
        }
    }
    if coasts.is_empty() {
        // own states facing an at-war segment whose map has a coastal province
        for s in &m.segments {
            if s.relation == Relation::War {
                coasts.insert(s.own_state);
            }
        }
    }
    let mut ports: Vec<ProvId> = coasts
        .iter()
        .flat_map(|s| w.state_provs.get(s).into_iter().flatten())
        .filter(|p| w.provs.get(p).is_some_and(|x| x.coastal))
        .copied()
        .collect();
    ports.sort_unstable();
    let guarded: BTreeSet<ProvId> = w.divs.iter().filter_map(|d| d.province).collect();
    let mut out = OpIntents::new();
    let mut free = reserve.iter();
    for p in ports {
        if guarded.contains(&p) {
            continue;
        }
        let Some(d) = free.next() else { break };
        out.insert(d.clone(), (Intent::Guard { at: p }, format!("port:{p}")));
    }
    out
}

/// What `hoi4_front_plan {enemy}` answers that the unit layer uses (a built read no layer called before). Its hold
/// need is NOT used: it is a state-level heuristic without rivers, forts, air or weather, on vanilla
/// files only (its own module doc); the front model's need replaces it. Its ranked attack routes
/// and second lines are used: routes give a computed operation its objectives in order, second
/// lines are where fallback lines are drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrontPlanRead {
    /// enemy tag -> ranked routes (states in order, entry first) with the tool's score
    pub routes: BTreeMap<String, Vec<(Vec<StateId>, f64)>>,
    /// enemy tag -> second-line own states
    pub second_lines: BTreeMap<String, Vec<StateId>>,
}

impl FrontPlanRead {
    pub fn from_body(b: &Value) -> FrontPlanRead {
        let mut out = FrontPlanRead::default();
        let ids = |v: &Value| -> Vec<StateId> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    x["state_id"]
                        .as_u64()
                        .or(x["id"].as_u64())
                        .or(x["state"].as_u64())
                        .or(x.as_u64())
                        .map(|s| s as u32)
                })
                .collect()
        };
        for f in b["fronts"].as_array().into_iter().flatten() {
            let Some(tag) = f["enemy"].as_str() else {
                continue;
            };
            for a in f["axes"].as_array().into_iter().flatten() {
                let route = ids(&a["route"]);
                if !route.is_empty() {
                    out.routes
                        .entry(tag.to_string())
                        .or_default()
                        .push((route, a["score"].as_f64().unwrap_or(0.0)));
                }
            }
            let second = ids(&f["second_line"]);
            if !second.is_empty() {
                out.second_lines
                    .entry(tag.to_string())
                    .or_default()
                    .extend(second);
            }
        }
        out
    }
}

/// Fallback lines (`hoi4_army_fallback`, built and never called before): an army holding an
/// at-war segment that is not held (thin or empty against its need, or the defence odds under the
/// hold confidence) gets one fallback line behind it, drawn once: through the front plan's second
/// line for that enemy, else through its own states one step back from the border (adjacent to the
/// segment's own state, touching no enemy state). The game moves the army there when the plan
/// executes and the front breaks. Returns (army, states, cause).
///
/// The task map decides (a campaign game: a fallback line pulled an army off a border it held
/// against an enemy, another drew from the attacking group): no line for an army most of whose
/// divisions carry a front task (`front`, the group plan owns where they stand), nor for one that
/// holds another at-war segment, held, with enemy divisions seen across.
pub fn fallback_lines(
    w: &World,
    m: &FrontModel,
    fp: &FrontPlanRead,
    hold_confidence: f64,
    front: &BTreeMap<String, super::alloc::FrontTask>,
) -> Vec<(String, Vec<StateId>, String)> {
    let mut out: BTreeMap<String, (Vec<StateId>, String)> = BTreeMap::new();
    for s in m.segments.iter().filter(|s| s.relation == Relation::War) {
        let weak = s.coverage != super::front::Coverage::Held || s.defend.p < hold_confidence;
        if !weak {
            continue;
        }
        let mut n: BTreeMap<&str, usize> = BTreeMap::new();
        for i in &s.own {
            if let Some(a) = w.divs[*i].army.as_deref() {
                *n.entry(a).or_default() += 1;
            }
        }
        let Some(army) = n.into_iter().max_by_key(|x| x.1).map(|x| x.0.to_string()) else {
            continue;
        };
        if out.contains_key(&army) {
            continue;
        }
        let Some(a) = w.army_index.get(&army).map(|i| &w.armies[*i]) else {
            continue;
        };
        let on_front = a
            .divs
            .iter()
            .filter(|i| front.contains_key(&w.divs[**i].id))
            .count();
        if on_front * 2 > a.divs.len() {
            continue;
        }
        let holds_other = m.segments.iter().any(|o| {
            o.key != s.key
                && o.relation == Relation::War
                && o.coverage == super::front::Coverage::Held
                && o.enemy_seen.is_some_and(|e| e > 0.0)
                && o.own
                    .iter()
                    .any(|i| w.divs[*i].army.as_deref() == Some(army.as_str()))
        });
        if holds_other {
            continue;
        }
        let mut states: Vec<StateId> = fp
            .second_lines
            .get(&s.tag)
            .map(|v| v.iter().copied().filter(|x| w.is_own(*x)).take(8).collect())
            .unwrap_or_default();
        if states.is_empty() {
            states = w
                .adj
                .get(&s.own_state)
                .into_iter()
                .flatten()
                .copied()
                .filter(|x| {
                    w.is_own(*x)
                        && !w
                            .adj
                            .get(x)
                            .into_iter()
                            .flatten()
                            .any(|y| w.hostile.contains(w.controller(*y).unwrap_or("")))
                })
                .take(8)
                .collect();
        }
        if states.is_empty() {
            continue;
        }
        let cause = format!("fallback:{}:{}", s.key, s.coverage.name());
        out.insert(army, (states, cause));
    }
    out.into_iter().map(|(a, (s, c))| (a, s, c)).collect()
}

/// Divisions outside every army as the armies read itself names them (no intent can reach them): one `hoi4_army_assign {state_id}` per
/// state they stand in (the game folds them into an army there, or a new one). The preview read
/// `hoi4_army_assign_plan` is not called: the order refuses with the same typed reasons before any
/// input, so the read would add a call and change no decision.
pub fn unassigned_states(w: &World) -> Vec<(StateId, usize)> {
    let mut n: BTreeMap<StateId, usize> = BTreeMap::new();
    for d in w
        .unassigned
        .iter()
        .filter_map(|i| w.divs.get(*i))
        .filter(|d| d.army.is_none())
    {
        if let Some(s) = d.state {
            *n.entry(s).or_default() += 1;
        }
    }
    n.into_iter().collect()
}

/// Paradrops: own paratrooper divisions (template facts) dropped onto an enemy state behind the
/// line (no own state touches it) next to an axis objective, when the air share there reaches the
/// gate. Optional element: nothing happens without paratroopers and air.
pub fn paradrops(
    w: &World,
    op: &Operation,
    para_armies: &BTreeMap<String, StateId>,
    p: &TheatreParams,
    hour: GameHour,
) -> Vec<Order> {
    let mut out = Vec::new();
    if !matches!(op.phase, Phase::Breakthrough | Phase::Exploit) {
        return out;
    }
    let behind: Vec<StateId> = op
        .axes
        .iter()
        .flat_map(|a| a.objectives.iter().copied())
        .filter(|s| !w.is_own(*s))
        .filter(|s| !w.adj.get(s).into_iter().flatten().any(|n| w.is_own(*n)))
        .filter(|s| w.air_share.get(s).is_some_and(|a| *a >= p.air_gate))
        .collect();
    let Some(target) = behind.first() else {
        return out;
    };
    let Some(prov) = w.state_provs.get(target).and_then(|v| v.first()) else {
        return out;
    };
    for (army, base) in para_armies {
        if !w.army_index.contains_key(army) {
            continue;
        }
        out.push(Order {
            id: format!("u:{hour}:para:{}:{army}", op.id),
            lane: super::control::LANE,
            tool: "hoi4_paradrop".into(),
            args: json!({"army": army, "from_state": base, "target_province": prov, "execute": true}),
            objects: vec![format!("army:{army}")],
            cause: format!("{}:drop:{target}", op.id),
            value: 3.0,
            expect: None,
            undoes: Vec::new(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::front::{FrontModel, FrontParams};
    use crate::exec_units::odds::GroundRules;
    use crate::exec_units::ops::{self, Axis};
    use crate::exec_units::synth;
    use crate::exec_units::world::TemplateBook;

    fn model(w: &World) -> FrontModel {
        FrontModel::build(
            w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        )
    }

    fn three_axes(w: &World) -> Operation {
        let axes = (0..3)
            .map(|k| Axis {
                group: Some(format!("G{k}")),
                armies: vec![format!("A{}", k * 5)],
                from_states: vec![1 + k as u32 * 4],
                objectives: vec![1001 + k as u32 * 4],
            })
            .collect();
        let _ = w;
        let mut o = Operation::new("op_multi", vec!["E".into()], axes, 0);
        o.params.attack_line = 0.0;
        o
    }

    #[test]
    fn three_army_groups_three_axes_one_operation() {
        let w = synth::line(12, 360, 2.0);
        assert!(w.groups.len() >= 3);
        let m = model(&w);
        let mut op = three_axes(&w);
        ops::step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough);
        let out = ops::outputs(std::slice::from_ref(&op), &w, &m);
        let armies: BTreeSet<&String> = out.armies_want.keys().collect();
        assert_eq!(armies.len(), 3);
    }

    #[test]
    fn mud_holds_the_start_and_stops_the_axis_without_a_calendar() {
        let mut w = synth::line(4, 96, 2.0);
        for s in [1001, 1002] {
            w.weather_attack.insert(s, -0.4);
        }
        let m = model(&w);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        assert!(ground_ready(&op, &m, &TheatreParams::default()).is_err());
        op.phase = Phase::Breakthrough;
        let wish = axis_wishes(&op, &m, &w, &TheatreParams::default());
        assert!(wish.values().all(|(go, why)| !go && why.contains("ground")));
        w.weather_attack.clear();
        let m = model(&w);
        assert!(ground_ready(&op, &m, &TheatreParams::default()).is_ok());
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| *go));
    }

    #[test]
    fn supply_stops_an_axis_and_the_band_holds_it_until_recovered() {
        let mut w = synth::line(4, 96, 2.0);
        for d in w.divs.iter_mut() {
            d.supply = 0.3;
        }
        let m = model(&w);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        op.phase = Phase::Breakthrough;
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| !go));
        // supply just above the floor, plans stopped: not yet (the band)
        for d in w.divs.iter_mut() {
            d.supply = 0.45;
        }
        for a in w.armies.iter_mut() {
            a.executing = false;
        }
        let m = model(&w);
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| !go));
        for d in w.divs.iter_mut() {
            d.supply = 0.9;
        }
        let m = model(&w);
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| *go));
    }

    /// The axis supply is its army's own (a live bed stopped six armies at 0.16 from the lowest
    /// per-state mean of the states the axes started from, while the armies read 96 to 100%): a
    /// starving stack of other divisions in the axis's start state never stops the army; the
    /// army's own low mean does, each division weighed by its need when read.
    #[test]
    fn the_axis_supply_is_its_armys_own_need_weighted_mean() {
        let mut w = synth::line(4, 96, 2.0);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        op.phase = Phase::Breakthrough;
        let army = op.axes[0].armies[0].clone();
        let start = op.axes[0].from_states[0];
        // the start state's divisions not of the army starve; the army's own are supplied
        for d in w.divs.iter_mut() {
            if d.army.as_deref() != Some(army.as_str()) && d.state == Some(start) {
                d.supply = 0.05;
            }
        }
        let m = model(&w);
        assert!(
            axis_wishes(&op, &m, &w, &TheatreParams::default())
                .values()
                .all(|(go, _)| *go),
            "a stack not of the army stops nothing"
        );
        // the army's own: one heavy division starving outweighs light supplied ones
        let ai = w.army_index[&army];
        let own: Vec<usize> = w.armies[ai].divs.clone();
        for (k, d) in own.iter().enumerate() {
            let x = &mut w.divs[*d];
            (x.supply, x.supply_need) = if k == 0 {
                (0.1, Some(100.0))
            } else {
                (1.0, Some(1.0))
            };
        }
        let m = model(&w);
        let wish = axis_wishes(&op, &m, &w, &TheatreParams::default());
        assert!(
            wish.values().all(|(go, why)| !go
                && why.contains("the attacking divisions")
                && why.contains("resumes at")),
            "{wish:?}"
        );
        // the recorded West (D:69716, 0.44 under 0.50 on the army's mean): the starving division
        // stands behind the line; the divisions on the attacked stretch are supplied and attack
        let rear = own[0];
        w.divs[rear].state = None;
        w.divs[rear].in_combat = false;
        let m = model(&w);
        let wish = axis_wishes(&op, &m, &w, &TheatreParams::default());
        assert!(
            wish.values().all(|(go, _)| *go),
            "a starving rear does not stop the attack: {wish:?}"
        );
    }

    #[test]
    fn landings_are_drawn_then_gated_by_the_games_own_test_then_launched_together() {
        let mut w = synth::line(2, 48, 2.0);
        let mut sea = SeaOp {
            landings: vec![
                ("A0".into(), 1, 1001, Some(10010)),
                ("A1".into(), 2, 1002, Some(10020)),
            ],
            air_share: Some(0.9),
            prep_days: Some(5.0),
            ..Default::default()
        };
        let p = TheatreParams::default();
        let (o, _) = sea.orders("sealion", &w, None, &p, false, 1);
        assert_eq!(o.len(), 2);
        assert!(o.iter().all(|x| x.tool == "hoi4_naval_invasion"));
        let gates = |ok: bool, prep: f64| {
            json!({"orders": [
            {"id": 7, "landing_province": 10010, "can_transfer": ok, "preparation_days_done": prep},
            {"id": 8, "landing_province": 10020, "can_transfer": true, "preparation_days_done": prep}]})
        };
        let (o, why) = sea.orders("sealion", &w, Some(&gates(false, 9.0)), &p, true, 2);
        assert!(o.is_empty() && why.unwrap().contains("cannot transfer"));
        let (o, why) = sea.orders("sealion", &w, Some(&gates(true, 2.0)), &p, true, 3);
        assert!(o.is_empty() && why.unwrap().contains("prepared"));
        assert!(sea.ready(&w, Some(&gates(true, 6.0)), &p));
        let (o, why) = sea.orders("sealion", &w, Some(&gates(true, 6.0)), &p, true, 4);
        assert!(why.is_none());
        assert_eq!(o.len(), 2, "every landing in the same hour");
        assert!(o
            .iter()
            .all(|x| x.tool == "hoi4_army_plan" && x.args["execute"] == true));
        // the beach of A0 is ours: a follow army moves through it
        w.states.get_mut(&1001).unwrap().controller = Some(synth::PLAYER.into());
        sea.follow = vec!["A1".into()];
        let (o, _) = sea.orders("sealion", &w, None, &p, true, 30);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].args["province_id"], 10010);
    }

    #[test]
    fn without_the_gates_read_the_planned_sea_ratio_decides() {
        let w = synth::line(2, 48, 2.0);
        let mut sea = SeaOp {
            landings: vec![("A0".into(), 1, 1001, None)],
            air_share: Some(0.9),
            sea_ratio: Some(0.8),
            drawn: true,
            ..Default::default()
        };
        let p = TheatreParams::default();
        assert!(sea
            .gates(&w, None, &p)
            .unwrap_err()
            .contains("sea strength"));
        sea.sea_ratio = Some(2.0);
        assert!(sea.gates(&w, None, &p).is_ok());
        sea.sea_ratio = None;
        assert!(sea.gates(&w, None, &p).is_err());
    }

    #[test]
    fn a_thin_war_segment_gets_one_fallback_line_behind_it() {
        let mut w = synth::line(4, 8, 20.0);
        // a rear state behind the line, touching no enemy
        w.states.insert(
            500,
            crate::exec_units::world::StateInfo {
                id: 500,
                owner: Some(synth::PLAYER.into()),
                controller: Some(synth::PLAYER.into()),
                ..Default::default()
            },
        );
        for o in 1..=4u32 {
            w.adj.entry(o).or_default().insert(500);
            w.adj.entry(500).or_default().insert(o);
        }
        let m = model(&w);
        let lines = fallback_lines(&w, &m, &FrontPlanRead::default(), 0.6, &BTreeMap::new());
        assert!(lines.iter().all(|l| l.1 == vec![500]), "{lines:?}");
        assert!(!lines.is_empty());
        // an army whose divisions are on a group front gets no line: the group plan owns them
        let front: BTreeMap<String, crate::exec_units::alloc::FrontTask> = w
            .divs
            .iter()
            .map(|d| (d.id.clone(), ("G".to_string(), 1)))
            .collect();
        assert!(fallback_lines(&w, &m, &FrontPlanRead::default(), 0.6, &front).is_empty());
        for (_, states, cause) in &lines {
            assert!(states.iter().all(|s| w.is_own(*s)));
            assert!(cause.starts_with("fallback:"));
        }
        let fp = FrontPlanRead::from_body(
            &json!({"fronts": [{"enemy": "E", "second_line": [{"state_id": 2}, {"state_id": 3}],
            "axes": [{"route": [{"state_id": 1001}, {"state_id": 1002}], "score": 4.0}]}]}),
        );
        assert_eq!(fp.routes["E"][0].0, vec![1001, 1002]);
        let lines = fallback_lines(&w, &m, &fp, 0.6, &BTreeMap::new());
        assert!(lines.iter().all(|l| l.1 == vec![2, 3]));
    }

    #[test]
    fn divisions_outside_armies_are_found_per_state() {
        let mut w = synth::line(2, 24, 2.0);
        w.divs[0].army = None;
        w.divs[1].army = None;
        // a division another read lists without an army is not unassigned on that alone: only
        // those the armies read names outside every army
        assert!(unassigned_states(&w).is_empty());
        w.unassigned.extend([0, 1]);
        let u = unassigned_states(&w);
        assert_eq!(u.iter().map(|x| x.1).sum::<usize>(), 2);
    }

    #[test]
    fn ports_get_one_guard_each_from_the_reserve() {
        let mut w = synth::line(8, 48, 2.0);
        // move everyone off the coastal provinces
        for d in w.divs.iter_mut() {
            d.province = Some(d.state.unwrap() * 10);
        }
        let m = model(&w);
        let reserve: Vec<String> = vec!["d1".into(), "d2".into(), "d3".into()];
        let g = port_guards(&w, &m, &reserve, &json!({}));
        let ports: BTreeSet<ProvId> = w
            .provs
            .values()
            .filter(|p| p.coastal && w.is_own(p.state))
            .map(|p| p.id)
            .collect();
        assert_eq!(g.len(), ports.len().min(3));
        assert!(g.values().all(|(i, _)| matches!(i, Intent::Guard { .. })));
    }

    #[test]
    fn paratroopers_drop_only_behind_the_line_under_own_air() {
        let mut w = synth::line(3, 72, 2.0);
        // objective 1003 behind the line: cut its link to own states
        for s in [2u32, 3] {
            w.adj.get_mut(&s).unwrap().remove(&1003);
        }
        w.adj.get_mut(&1003).unwrap().retain(|n| *n > 1000);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        op.axes[0].objectives = vec![1003];
        op.phase = Phase::Exploit;
        let paras: BTreeMap<String, StateId> = [("A2".to_string(), 3u32)].into();
        assert!(
            paradrops(&w, &op, &paras, &TheatreParams::default(), 1).is_empty(),
            "no air"
        );
        w.air_share.insert(1003, 0.8);
        let o = paradrops(&w, &op, &paras, &TheatreParams::default(), 1);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].tool, "hoi4_paradrop");
    }

    /// The allocation's seam: the divisions an axis receives are bounded by what the supply
    /// reaching its provinces keeps at the game's low-supply line (the game's own figures:
    /// province supply, the divisions' need, the LOW_SUPPLY define); an unread input is named and
    /// the bound falls back to the divisions standing there (never more).
    #[test]
    fn an_axis_carries_what_its_province_supply_keeps_at_the_games_low_line() {
        let read = json!({"defines": {"LOW_SUPPLY": 0.5},
            "divisions": [
                {"id": "a", "army": "A", "province_id": 1, "supply_ratio": 0.4, "supply_need": 2.0, "in_combat": true, "equipment_fill_min": 0.7,
                 "equipment": [{"archetype": "infantry_equipment", "have": 900.0, "need": 1000.0}]},
                {"id": "b", "army": "A", "province_id": 2, "supply_ratio": 0.6, "supply_need": 2.0, "equipment_fill_min": 0.9}],
            "provinces": [{"province_id": 1, "supply": 3.0, "demand": 6.0, "railway_level": 1,
                            "flows": [{"node": 5, "flow": 3.0, "node_kind": "hub"}]},
                          {"province_id": 2, "supply": 2.0, "demand": 2.0}]});
        let p = SupplyPicture::of(&read).unwrap();
        let both: BTreeSet<u32> = [1, 2].into();
        let c = p.carries(&both);
        // 5 supply over a 2-need division at the 0.5 line: 5 divisions
        assert_eq!(c.carries, Some(5), "{c:?}");
        let b = axis_bound(Some(&p), &both, Some(&json!({"fuel": {"ratio": 0.25}})));
        assert_eq!(
            (b.bound, b.fuel_ratio, b.fill_min),
            (5, Some(0.25), Some(0.7)),
            "{b:?}"
        );
        // unread: no supply for the provinces -> UNKNOWN, bound = the divisions standing there
        let none: BTreeSet<u32> = [9].into();
        let b = axis_bound(Some(&p), &none, None);
        assert_eq!(b.bound, 0);
        assert!(
            b.unknown.iter().any(|u| u.contains("fuel"))
                && b.unknown.iter().any(|u| u.contains("supply carry")),
            "{b:?}"
        );
        assert_eq!(b.row()["carry"]["carries"], json!("UNKNOWN:supply_carry"));
        // the operations' shortfall: the fighting army, its starving division (0.4 < 0.5), its hub, the lacking rifles
        let o = OpsShortfall::of(&p);
        assert_eq!(o.starving, 1);
        assert_eq!(o.hubs, [5u64].into());
        assert_eq!(o.need_of("infantry_equipment"), 100.0);
        assert!(o.unknown.iter().any(|u| u.contains("TRUCK_COST")), "{o:?}");
        // a read caught while the game rebuilds its supply map carries no picture
        assert!(SupplyPicture::of(&json!({"supply_available": false, "divisions": []})).is_none());
    }
}
