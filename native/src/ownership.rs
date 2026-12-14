//! ONE OWNERSHIP TABLE: for every action family (the tools that change one kind of thing in the
//! game), every resource the orders spend and every decision domain (each core lane and each tick
//! lane), exactly one owner, as data.
//!
//! An owner is an engine and a domain: `core:<lane>` or `tick:<lane>`. The table is used at three
//! places: the tick's lane list (`plan_run::lanes`: a tick lane whose domain another owner holds
//! is switched OFF, not deleted, with one row a game day naming what was switched off), the
//! tick's one order exit (`plan_run::State::act`: an order of a family the core owns is refused
//! with a row naming both) and the core's order gate (`owner_of`, called by the gate in
//! exec_loop). The special cases that came before are rows of this table: the core's pools
//! (`exec_owner_lanes::owned_by_core`) and the tick's refusal of army orders while the units lane
//! is hosted.
//!
//! Switched-off lanes are kept until their owner is validated live (the owner's ruling: disable
//! obsolete and competing implementations now, remove them once their replacements are fully
//! integrated and validated). Each switched-off row names what the lane did that its owner does
//! not do yet (`gap`), so nothing is lost silently.
use serde_json::{json, Value};

/// The facts of a run that decide who owns what: whether the hosted core runs, whether its units
/// lane runs, and the plan's keys that leave a pool with the tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub core: bool,
    pub units_hosted: bool,
    pub production_rows: bool,
}

impl Facts {
    /// The facts of a plan (the units lane hosted is the server's flag, given).
    pub fn of(plan: &Value, units_hosted: bool) -> Self {
        Self {
            core: plan["executor"]["core"] == json!(true),
            units_hosted,
            production_rows: plan["production"].as_array().is_some_and(|a| !a.is_empty())
                || plan["production_priority"].as_array().is_some_and(|a| !a.is_empty()),
        }
    }
}

/// When a family or a domain belongs to the core rather than the tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreWhen {
    /// never: the tick owns it (no core lane of it yet)
    Never,
    /// while the hosted core runs
    Core,
    /// while the core runs and the plan has no production rows (a dated allocation stays the
    /// tick's)
    CoreNoProductionRows,
    /// while the core's units lane is hosted
    UnitsHosted,
}

impl CoreWhen {
    fn holds(self, facts: Facts) -> bool {
        match self {
            CoreWhen::Never => false,
            CoreWhen::Core => facts.core,
            CoreWhen::CoreNoProductionRows => facts.core && !facts.production_rows,
            CoreWhen::UnitsHosted => facts.units_hosted,
        }
    }
}

/// One action family: its name, its tools, the core lane that owns it (and when), the tick lane
/// that owns it otherwise.
pub struct Family {
    pub name: &'static str,
    pub tools: &'static [&'static str],
    core_lane: &'static str,
    when: CoreWhen,
    pub tick_lane: &'static str,
}

/// THE FAMILIES. A tool in no family is unowned (a read, or a family not classified yet).
pub const FAMILIES: &[Family] = &[
    Family { name: "army", tools: &crate::plan_run::UNITS_LANE_ORDERS, core_lane: "units", when: CoreWhen::UnitsHosted, tick_lane: "war" },
    Family { name: "research", tools: &["hoi4_research_start", "hoi4_research_cancel"], core_lane: "research", when: CoreWhen::Core, tick_lane: "research" },
    Family { name: "construction", tools: &["hoi4_construction_add", "hoi4_construction_remove", "hoi4_construction_move"], core_lane: "construction", when: CoreWhen::Core, tick_lane: "construction" },
    Family { name: "factories", tools: &["hoi4_production_set", "hoi4_production_add", "hoi4_production_remove"], core_lane: "factories", when: CoreWhen::CoreNoProductionRows, tick_lane: "production" },
    Family { name: "dockyards", tools: &["hoi4_naval_production_add", "hoi4_naval_production_set", "hoi4_naval_production_remove"], core_lane: "dockyards", when: CoreWhen::CoreNoProductionRows, tick_lane: "naval_queue" },
    Family { name: "training", tools: &["hoi4_train", "hoi4_deploy_locations"], core_lane: "training", when: CoreWhen::Core, tick_lane: "training" },
    Family { name: "decisions", tools: &["hoi4_decision_take"], core_lane: "decisions", when: CoreWhen::Core, tick_lane: "decisions" },
    Family { name: "officer_corps", tools: &["hoi4_officer_corps"], core_lane: "officer_corps", when: CoreWhen::Core, tick_lane: "officer_corps" },
    // the clock: the plan's speed rules (plan_speed) and the core's speed writer are two writers
    // today; the tick's rules own it until the core's writer reads `speed.owner` (see conflicts)
    Family { name: "clock", tools: &["hoi4_set_speed", "hoi4_pause", "hoi4_unpause"], core_lane: "", when: CoreWhen::Never, tick_lane: "speed" },
    Family { name: "diplomacy", tools: &["hoi4_diplomacy_act"], core_lane: "", when: CoreWhen::Never, tick_lane: "diplomacy" },
    Family { name: "focus", tools: &["hoi4_focus_start", "hoi4_focus_cancel"], core_lane: "", when: CoreWhen::Never, tick_lane: "focus" },
    Family { name: "politics", tools: &["hoi4_politics_choose"], core_lane: "", when: CoreWhen::Never, tick_lane: "politics" },
    Family { name: "events", tools: &["hoi4_event_choose"], core_lane: "", when: CoreWhen::Never, tick_lane: "events" },
    Family { name: "templates", tools: &["hoi4_template_edit", "hoi4_template_create", "hoi4_template_delete", "hoi4_template_rename"], core_lane: "", when: CoreWhen::Never, tick_lane: "templates" },
    Family { name: "commanders", tools: &["hoi4_army_commander", "hoi4_general_trait"], core_lane: "", when: CoreWhen::Never, tick_lane: "command" },
    Family { name: "air", tools: &["hoi4_air_mission", "hoi4_air_rebase", "hoi4_air_assign", "hoi4_air_hold", "hoi4_air_wing_create"], core_lane: "", when: CoreWhen::Never, tick_lane: "air_plan" },
    Family { name: "doctrines", tools: &["hoi4_doctrine_adopt"], core_lane: "", when: CoreWhen::Never, tick_lane: "doctrines" },
    Family { name: "mio", tools: &["hoi4_mio_line", "hoi4_mio_trait", "hoi4_mio_policy"], core_lane: "", when: CoreWhen::Never, tick_lane: "mio" },
    Family { name: "intelligence", tools: &["hoi4_operative_recruit", "hoi4_operative_mission"], core_lane: "", when: CoreWhen::Never, tick_lane: "intelligence" },
    Family { name: "trade", tools: &["hoi4_trade", "hoi4_auto_import"], core_lane: "", when: CoreWhen::Never, tick_lane: "trade" },
];

/// A resource the orders spend and the families that spend it.
pub struct Resource {
    pub name: &'static str,
    pub spent_by: &'static [&'static str],
}

/// THE RESOURCES and their spending families (the owner of a resource is the owner of its
/// spenders: two engines among them is a conflict `conflicts` names).
pub const RESOURCES: &[Resource] = &[
    Resource { name: "political_power", spent_by: &["politics", "decisions", "diplomacy", "mio"] },
    Resource { name: "command_power", spent_by: &["officer_corps", "commanders"] },
    Resource { name: "army_experience", spent_by: &["templates", "doctrines", "officer_corps"] },
    Resource { name: "air_experience", spent_by: &["doctrines", "air"] },
    Resource { name: "navy_experience", spent_by: &["doctrines", "dockyards"] },
    Resource { name: "military_factories", spent_by: &["factories"] },
    Resource { name: "civilian_factories", spent_by: &["construction", "trade"] },
    Resource { name: "dockyards", spent_by: &["dockyards"] },
    Resource { name: "research_slots", spent_by: &["research"] },
    Resource { name: "manpower", spent_by: &["training"] },
    Resource { name: "equipment", spent_by: &["training", "army"] },
    Resource { name: "convoys", spent_by: &["trade", "dockyards"] },
    Resource { name: "input_route", spent_by: &["army", "diplomacy", "politics", "commanders", "air", "officer_corps", "mio", "intelligence", "templates", "doctrines", "events", "focus"] },
];

/// One decision domain of the tick: the lane, the owner of its domain (`core:<lane>` or
/// `tick:<lane>`), when that owner holds it, and what the lane did that its owner does not do
/// yet (said in the switched-off row; empty: nothing known).
pub struct Domain {
    pub lane: &'static str,
    pub owner: &'static str,
    when: CoreWhen,
    pub gap: &'static str,
}

/// THE TICK'S DOMAINS THAT HAVE ANOTHER OWNER (the consolidation groups, owner on the left).
/// A lane here is switched off while its owner holds the domain; a tick lane not here owns its
/// own domain. Lanes that also send a family only they own (the war lane's declarations, the
/// command lane's generals, the structure's field marshals, the armies' commanders) are not
/// here: they keep running and their orders of a family another owner holds are refused at the
/// tick's exit (`check`).
pub const DOMAINS: &[Domain] = &[
    // the core's units lane: the armies' fronts, plans, moves, groups, rests
    Domain { lane: "idle_armies", owner: "core:units", when: CoreWhen::UnitsHosted, gap: "" },
    Domain { lane: "rests", owner: "core:units", when: CoreWhen::UnitsHosted, gap: "a division resting by the plan's rest rows is sent back when its rest is over: the units lane rotates by its own strength reads, not the plan's rows" },
    Domain { lane: "army_groups", owner: "core:units", when: CoreWhen::UnitsHosted, gap: "the plan's army-group rows (named groups of named armies): the units lane groups by its own structure" },
    Domain { lane: "hold", owner: "core:units", when: CoreWhen::UnitsHosted, gap: "" },
    Domain { lane: "overdrawn", owner: "core:units", when: CoreWhen::UnitsHosted, gap: "armies pulled off a supply-overdrawn area (hoi4_army_move): the units lane's supply reads must pull them" },
    // the core's factories pool: one production owner
    Domain { lane: "factories", owner: "core:factories", when: CoreWhen::CoreNoProductionRows, gap: "" },
    Domain { lane: "production", owner: "core:factories", when: CoreWhen::CoreNoProductionRows, gap: "" },
    Domain { lane: "balance", owner: "core:factories", when: CoreWhen::CoreNoProductionRows, gap: "the line balance between kinds by the stock's days of cover" },
    Domain { lane: "stockpile", owner: "core:factories", when: CoreWhen::CoreNoProductionRows, gap: "a shortage the front feels or a cover target moves factories to that equipment first" },
    // the core's dockyards pool
    Domain { lane: "dockyards", owner: "core:dockyards", when: CoreWhen::CoreNoProductionRows, gap: "" },
    Domain { lane: "naval_queue", owner: "core:dockyards", when: CoreWhen::CoreNoProductionRows, gap: "" },
    Domain { lane: "convoys", owner: "core:dockyards", when: CoreWhen::CoreNoProductionRows, gap: "convoys built on military factories when no dockyard is free" },
    // trade
    Domain { lane: "import_budget", owner: "tick:trade", when: CoreWhen::Core, gap: "the game's automatic import budget (hoi4_auto_import)" },
    Domain { lane: "resources", owner: "tick:trade", when: CoreWhen::Core, gap: "" },
    // one air owner
    Domain { lane: "air_idle", owner: "tick:air_plan", when: CoreWhen::Core, gap: "a wing without a mission at peace is held on the ground (hoi4_air_hold); at war air_plan's war missions fly it" },
    Domain { lane: "air_reserve", owner: "tick:air_plan", when: CoreWhen::Core, gap: "wings made from planes in the reserve beyond the plan's rows" },
    Domain { lane: "air_superiority", owner: "tick:air_plan", when: CoreWhen::Core, gap: "fighters moved to the zone where the enemy's air superiority is highest" },
    Domain { lane: "air_attach", owner: "tick:air_plan", when: CoreWhen::Core, gap: "wings attached to the armies they support" },
    // one template owner
    Domain { lane: "formations", owner: "tick:templates", when: CoreWhen::Core, gap: "a weak template fielded is disbanded or retrained by the plan's disband list" },
    Domain { lane: "template_cleanup", owner: "tick:templates", when: CoreWhen::Core, gap: "unused templates deleted or renamed" },
];

/// The engine that owns a family under `facts`.
fn owner(f: &Family, facts: Facts) -> String {
    if f.when.holds(facts) {
        format!("core:{}", f.core_lane)
    } else {
        format!("tick:{}", f.tick_lane)
    }
}

/// The family of a tool, if it has one.
pub fn family_of(tool: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.tools.contains(&tool))
}

/// THE CHECK FOR THE CORE'S ORDER GATE: the owner of a tool's family under `facts` (None: the
/// tool has no family, a read or a kind not classified).
pub fn owner_of(tool: &str, facts: Facts) -> Option<String> {
    family_of(tool).map(|f| owner(f, facts))
}

/// THE CHECK at an engine's order exit: Ok when `producer` (`core:<lane>` or `tick:<lane>`) is of
/// the engine that owns the tool's family (or the tool has none), else the refusal's row:
/// `ownership_violation` with the family, the owner and the producer.
pub fn check(producer: &str, tool: &str, facts: Facts) -> Result<(), Value> {
    let Some(f) = family_of(tool) else {
        return Ok(());
    };
    let owner = owner(f, facts);
    let engine = |s: &str| s.split(':').next().unwrap_or("").to_string();
    if engine(&owner) == engine(producer) {
        return Ok(());
    }
    Err(json!({"fault": "ownership_violation", "family": f.name, "tool": tool, "owner": owner,
        "producer": producer,
        "why": format!("{tool} is of the {} family, owned by {owner}; {producer} may not send it", f.name)}))
}

/// The domain row of a tick lane switched off under `facts` (None: the lane runs).
pub fn switched_off(lane: &str, facts: Facts) -> Option<&'static Domain> {
    DOMAINS.iter().find(|d| d.lane == lane && d.when.holds(facts))
}

/// The day row of the switched-off lanes among `lanes` (the tick's names): each with its owner
/// and its gap. None when nothing is switched off.
pub fn switched_off_row(lanes: &[&str], facts: Facts) -> Option<Value> {
    let off: Vec<Value> = DOMAINS
        .iter()
        .filter(|d| d.when.holds(facts) && lanes.contains(&d.lane))
        .map(|d| json!({"lane": d.lane, "owner": d.owner, "gap": d.gap}))
        .collect();
    (!off.is_empty()).then(|| json!({"kind": "ownership_switched_off", "lanes": off,
        "why": "tick lanes whose domain another owner holds do not decide it (kept, not deleted, until the owner is validated live)"}))
}

/// The table as one row (the run's start): every family's owner, every resource's spenders by
/// engine and the switched-off tick lanes under `facts`.
pub fn table(facts: Facts) -> Value {
    let families: serde_json::Map<String, Value> =
        FAMILIES.iter().map(|f| (f.name.to_string(), json!(owner(f, facts)))).collect();
    let resources: serde_json::Map<String, Value> = RESOURCES
        .iter()
        .map(|r| {
            let owners: Vec<String> = r
                .spent_by
                .iter()
                .filter_map(|n| FAMILIES.iter().find(|f| f.name == *n))
                .map(|f| owner(f, facts))
                .collect();
            (r.name.to_string(), json!(owners))
        })
        .collect();
    let off: Vec<&str> = DOMAINS.iter().filter(|d| d.when.holds(facts)).map(|d| d.lane).collect();
    json!({"kind": "ownership", "families": families, "resources": resources, "switched_off": off,
        "conflicts": conflicts(facts)})
}

/// What the table shows under `facts`: a resource spent by families of both engines (two
/// spenders of one pool that do not see each other's orders).
pub fn conflicts(facts: Facts) -> Vec<Value> {
    let mut out = Vec::new();
    for r in RESOURCES {
        let mut core = Vec::new();
        let mut tick = Vec::new();
        for n in r.spent_by {
            if let Some(f) = FAMILIES.iter().find(|f| f.name == *n) {
                if owner(f, facts).starts_with("core:") {
                    core.push(f.name);
                } else {
                    tick.push(f.name);
                }
            }
        }
        if !core.is_empty() && !tick.is_empty() {
            out.push(json!({"resource": r.name, "core": core, "tick": tick}));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTED: Facts = Facts { core: true, units_hosted: true, production_rows: false };

    /// The pools and the army orders are rows of one table; without the core everything is the
    /// tick's.
    #[test]
    fn the_pools_and_the_army_orders_are_rows_of_one_table() {
        assert_eq!(owner_of("hoi4_army_front", HOSTED).as_deref(), Some("core:units"));
        assert!(check("tick:war", "hoi4_army_front", HOSTED).is_err());
        assert!(check("core:units", "hoi4_army_front", HOSTED).is_ok());
        assert_eq!(owner_of("hoi4_research_start", HOSTED).as_deref(), Some("core:research"));
        let rows = Facts { production_rows: true, ..HOSTED };
        assert_eq!(owner_of("hoi4_production_set", rows).as_deref(), Some("tick:production"));
        assert!(check("core:factories", "hoi4_production_set", rows).is_err());
        let none = Facts::default();
        for f in FAMILIES {
            for t in f.tools {
                assert!(check("tick:any", t, none).is_ok(), "{t}");
            }
        }
        assert_eq!(owner_of("hoi4_army_state", HOSTED), None, "a read has no owner");
        let f = Facts::of(&json!({"executor": {"core": true}, "production": [{"id": "x"}]}), false);
        assert_eq!(f, Facts { core: true, units_hosted: false, production_rows: true });
    }

    /// Every family names one owner, every tool is in one family; the conflicts under the hosted
    /// core are the resources both engines spend.
    #[test]
    fn the_table_names_one_owner_each_and_the_cross_engine_spenders() {
        let t = table(HOSTED);
        assert_eq!(t["families"].as_object().unwrap().len(), FAMILIES.len());
        let c: Vec<String> = conflicts(HOSTED).iter().map(|r| r["resource"].as_str().unwrap().to_string()).collect();
        for r in ["political_power", "command_power", "army_experience", "input_route"] {
            assert!(c.contains(&r.to_string()), "{r}: {c:?}");
        }
        assert!(!c.contains(&"research_slots".to_string()));
        assert!(conflicts(Facts::default()).is_empty(), "one engine: no cross-engine spender");
        let mut names: Vec<&str> = FAMILIES.iter().flat_map(|f| f.tools.iter().copied()).collect();
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n, "a tool in two families");
        let mut lanes: Vec<&str> = DOMAINS.iter().map(|d| d.lane).collect();
        let n = lanes.len();
        lanes.sort_unstable();
        lanes.dedup();
        assert_eq!(lanes.len(), n, "a tick lane with two owners");
    }

    /// The consolidation groups: under the hosted core a tick lane whose domain another owner
    /// holds is switched off with a row naming its owner; without the core nothing is.
    #[test]
    fn competing_tick_lanes_are_switched_off_under_the_hosted_core() {
        assert_eq!(switched_off("idle_armies", HOSTED).map(|d| d.owner), Some("core:units"));
        assert_eq!(switched_off("stockpile", HOSTED).map(|d| d.owner), Some("core:factories"));
        assert_eq!(switched_off("convoys", HOSTED).map(|d| d.owner), Some("core:dockyards"));
        assert_eq!(switched_off("import_budget", HOSTED).map(|d| d.owner), Some("tick:trade"));
        assert_eq!(switched_off("air_idle", HOSTED).map(|d| d.owner), Some("tick:air_plan"));
        assert_eq!(switched_off("template_cleanup", HOSTED).map(|d| d.owner), Some("tick:templates"));
        assert!(switched_off("air_plan", HOSTED).is_none(), "the owner runs");
        assert!(switched_off("war", HOSTED).is_none(), "a lane with its own family runs");
        let rows = Facts { production_rows: true, ..HOSTED };
        assert!(switched_off("stockpile", rows).is_none(), "the plan's rows keep production with the tick");
        let no_units = Facts { units_hosted: false, ..HOSTED };
        assert!(switched_off("idle_armies", no_units).is_none());
        for d in DOMAINS {
            assert!(switched_off(d.lane, Facts::default()).is_none(), "{}", d.lane);
        }
        let row = switched_off_row(&["air_idle", "trade"], HOSTED).unwrap();
        assert_eq!(row["lanes"].as_array().unwrap().len(), 1, "{row}");
        assert!(switched_off_row(&["trade"], HOSTED).is_none());
    }
}
