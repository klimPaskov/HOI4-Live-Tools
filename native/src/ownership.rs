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
//! Switched-off lanes are kept until their owner is validated live (disable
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
                || plan["production_priority"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()),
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
    Family {
        name: "army",
        tools: &crate::plan_run::UNITS_LANE_ORDERS,
        core_lane: "units",
        when: CoreWhen::UnitsHosted,
        tick_lane: "war",
    },
    Family {
        name: "research",
        tools: &["hoi4_research_start", "hoi4_research_cancel"],
        core_lane: "research",
        when: CoreWhen::Core,
        tick_lane: "research",
    },
    Family {
        name: "construction",
        tools: &[
            "hoi4_construction_add",
            "hoi4_construction_remove",
            "hoi4_construction_move",
        ],
        core_lane: "construction",
        when: CoreWhen::Core,
        tick_lane: "construction",
    },
    Family {
        name: "factories",
        tools: &[
            "hoi4_production_set",
            "hoi4_production_add",
            "hoi4_production_remove",
        ],
        core_lane: "factories",
        when: CoreWhen::Core,
        tick_lane: "production",
    },
    Family {
        name: "dockyards",
        tools: &[
            "hoi4_naval_production_add",
            "hoi4_naval_production_set",
            "hoi4_naval_production_remove",
        ],
        core_lane: "dockyards",
        when: CoreWhen::Core,
        tick_lane: "naval_queue",
    },
    Family {
        name: "training",
        tools: &["hoi4_train", "hoi4_deploy_locations"],
        core_lane: "training",
        when: CoreWhen::Core,
        tick_lane: "training",
    },
    Family {
        name: "decisions",
        tools: &["hoi4_decision_take"],
        core_lane: "decisions",
        when: CoreWhen::Core,
        tick_lane: "decisions",
    },
    Family {
        name: "officer_corps",
        tools: &["hoi4_officer_corps"],
        core_lane: "officer_corps",
        when: CoreWhen::Core,
        tick_lane: "officer_corps",
    },
    // the clock: the plan's speed rules (plan_speed) and the core's speed writer are two writers
    // today; the tick's rules own it until the core's writer reads `speed.owner` (see conflicts)
    Family {
        name: "clock",
        tools: &["hoi4_set_speed", "hoi4_pause", "hoi4_unpause"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "speed",
    },
    Family {
        name: "diplomacy",
        tools: &["hoi4_diplomacy_act"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "diplomacy",
    },
    Family {
        name: "focus",
        tools: &["hoi4_focus_start", "hoi4_focus_cancel"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "focus",
    },
    Family {
        name: "politics",
        tools: &["hoi4_politics_choose"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "politics",
    },
    Family {
        name: "events",
        tools: &["hoi4_event_choose"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "events",
    },
    Family {
        name: "templates",
        tools: &[
            "hoi4_template_edit",
            "hoi4_template_create",
            "hoi4_template_delete",
            "hoi4_template_rename",
        ],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "templates",
    },
    Family {
        name: "commanders",
        tools: &["hoi4_army_commander", "hoi4_general_trait"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "command",
    },
    Family {
        name: "air",
        tools: &[
            "hoi4_air_mission",
            "hoi4_air_rebase",
            "hoi4_air_assign",
            "hoi4_air_hold",
            "hoi4_air_wing_create",
            "hoi4_air_attach",
        ],
        core_lane: "air",
        when: CoreWhen::Core,
        tick_lane: "air_plan",
    },
    // the experience owner of the core decides spirits and doctrines on one scale per point
    Family {
        name: "doctrines",
        tools: &["hoi4_doctrine_adopt"],
        core_lane: "officer_corps",
        when: CoreWhen::Core,
        tick_lane: "doctrines",
    },
    Family {
        name: "mio",
        tools: &["hoi4_mio_line", "hoi4_mio_trait", "hoi4_mio_policy"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "mio",
    },
    Family {
        name: "intelligence",
        tools: &["hoi4_operative_recruit", "hoi4_operative_mission"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "intelligence",
    },
    Family {
        name: "trade",
        tools: &["hoi4_trade", "hoi4_auto_import"],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "trade",
    },
    // the fleets: the tick's navy step is their one owner (no core lane of them yet)
    Family {
        name: "fleets",
        tools: &[
            "hoi4_fleet_mission",
            "hoi4_fleet_region",
            "hoi4_fleet_create",
            "hoi4_fleet_admiral",
            "hoi4_fleet_assign",
            "hoi4_fleet_merge",
            "hoi4_fleet_split",
            "hoi4_fleet_reserve",
        ],
        core_lane: "",
        when: CoreWhen::Never,
        tick_lane: "navy",
    },
];

/// A resource the orders spend and the families that spend it.
pub struct Resource {
    pub name: &'static str,
    pub spent_by: &'static [&'static str],
}

/// THE RESOURCES and their spending families (the owner of a resource is the owner of its
/// spenders: two engines among them is a conflict `conflicts` names).
pub const RESOURCES: &[Resource] = &[
    Resource {
        name: "political_power",
        spent_by: &["politics", "decisions", "diplomacy", "mio"],
    },
    Resource {
        name: "command_power",
        spent_by: &["officer_corps", "commanders"],
    },
    Resource {
        name: "army_experience",
        spent_by: &["templates", "doctrines", "officer_corps"],
    },
    Resource {
        name: "air_experience",
        spent_by: &["doctrines", "air"],
    },
    Resource {
        name: "navy_experience",
        spent_by: &["doctrines", "dockyards"],
    },
    Resource {
        name: "military_factories",
        spent_by: &["factories"],
    },
    Resource {
        name: "civilian_factories",
        spent_by: &["construction", "trade"],
    },
    Resource {
        name: "dockyards",
        spent_by: &["dockyards"],
    },
    Resource {
        name: "research_slots",
        spent_by: &["research"],
    },
    Resource {
        name: "manpower",
        spent_by: &["training"],
    },
    Resource {
        name: "equipment",
        spent_by: &["training", "army"],
    },
    Resource {
        name: "convoys",
        spent_by: &["trade", "dockyards"],
    },
    Resource {
        name: "input_route",
        spent_by: &[
            "army",
            "diplomacy",
            "politics",
            "commanders",
            "air",
            "officer_corps",
            "mio",
            "intelligence",
            "templates",
            "doctrines",
            "events",
            "focus",
        ],
    },
];

/// How a tick lane stands to the owner of its domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ruling {
    /// the owner decides the same thing: the lane is switched off (kept, not deleted) and an
    /// order from it is refused at the exit
    Competing,
    /// the lane does something its owner does not do yet: it runs as the owner's delegate, and
    /// its orders of the tools it sends (`sends`) pass the exit under the owner's name
    Delegate,
}

/// One decision domain of the tick: the lane, the owner of its domain (`core:<lane>` or
/// `tick:<lane>`), when that owner holds it, the ruling, the order tools the lane sends, why it
/// is ruled so and what it does that its owner does not (a delegate's work; for a competing lane,
/// what is left for its owner to take over: said in the day row; empty: nothing known).
pub struct Domain {
    pub lane: &'static str,
    pub owner: &'static str,
    when: CoreWhen,
    pub ruling: Ruling,
    pub sends: &'static [&'static str],
    pub reason: &'static str,
    pub gap: &'static str,
}

use Ruling::{Competing, Delegate};

/// THE TICK'S DOMAINS THAT HAVE ANOTHER OWNER (the consolidation groups, owner on the left),
/// each ruled from what the lane's code sends and decides. A competing lane is switched off while
/// its owner holds the domain; a delegate runs and its orders pass under its owner's name; a tick
/// lane not here owns its own domain. Lanes that also send a family only they own (the war lane's
/// declarations, the command lane's generals, the structure's field marshals, the armies'
/// commanders) are not here: they keep running and their orders of a family another owner holds
/// are refused at the tick's exit (`check`).
pub const DOMAINS: &[Domain] = &[
    // the core's units lane: the armies' fronts, plans, moves, groups, rests. Every order these
    // lanes send is of the army family the units lane plans: two deciders of one army.
    Domain { lane: "idle_armies", owner: "core:units", when: CoreWhen::UnitsHosted, ruling: Competing,
        sends: &["hoi4_army_front", "hoi4_army_plan", "hoi4_army_offensive", "hoi4_army_move"],
        reason: "gives an army without an order its standing land orders: the units lane orders every army it plans",
        gap: "" },
    Domain { lane: "rests", owner: "core:units", when: CoreWhen::UnitsHosted, ruling: Competing, sends: &[],
        reason: "ends the rests the tick's casualty and air rules started and frees the army for the tick's war step, which does not drive armies the units lane plans",
        gap: "an army resting after heavy casualties or under enemy air superiority until its rest is over: the units lane's rotation must rest it" },
    Domain { lane: "army_groups", owner: "core:units", when: CoreWhen::UnitsHosted, ruling: Competing,
        sends: &["hoi4_army_group_create"],
        reason: "creates army groups of the plan's armies: the units lane groups the armies it plans (the command step keeps assigning their field marshals)",
        gap: "the plan's army-group rows (named groups of named armies) as a prior of the units lane's grouping" },
    Domain { lane: "hold", owner: "core:units", when: CoreWhen::UnitsHosted, ruling: Competing,
        sends: &["hoi4_army_front", "hoi4_army_plan", "hoi4_army_move"],
        reason: "the war block's holds as land orders: the units lane holds its own fronts",
        gap: "" },
    Domain { lane: "overdrawn", owner: "core:units", when: CoreWhen::UnitsHosted, ruling: Competing,
        sends: &["hoi4_army_move"],
        reason: "moves divisions of an army: the units lane moves the armies it plans",
        gap: "divisions pulled off a supply-overdrawn area to provinces with supply room (hoi4_army_move with divisions): the units lane's supply reads must pull them" },
    // the core's factories pool: one decider of the military factories
    Domain { lane: "factories", owner: "core:factories", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_production_add", "hoi4_production_set"],
        reason: "gives free military factories to lines: the factories pool allocates them", gap: "" },
    Domain { lane: "production", owner: "core:factories", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_production_add", "hoi4_production_set", "hoi4_production_remove"],
        reason: "the plan's production lines: the factories pool allocates the lines", gap: "" },
    Domain { lane: "balance", owner: "core:factories", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_production_add", "hoi4_production_set"],
        reason: "feeds free military factories by need: the factories pool ranks the same needs (what nothing makes, the fielded divisions' shortfall, the drained stocks' days of cover)",
        gap: "" },
    Domain { lane: "stockpile", owner: "core:factories", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_production_add", "hoi4_production_set"],
        reason: "gives idle military factories to the equipment lowest below its cover: the factories pool ranks the same covers",
        gap: "waking the player when a cover is critical and no factory is idle" },
    // the core's dockyards pool: one decider of the dockyards
    Domain { lane: "dockyards", owner: "core:dockyards", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_production_add", "hoi4_production_set"],
        reason: "gives idle dockyards to the plan's naval wants: the dockyards pool allocates them", gap: "" },
    Domain { lane: "naval_queue", owner: "core:dockyards", when: CoreWhen::CoreNoProductionRows, ruling: Delegate,
        sends: &["hoi4_production_set"],
        reason: "removes hulls the plan does not name once under half built: the dockyards pool only adds and fills lines",
        gap: "the start naval queue cut to the plan's hulls" },
    Domain { lane: "convoys", owner: "core:dockyards", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_production_add", "hoi4_production_set"],
        reason: "puts idle dockyards on convoys when the free convoys are short: the dockyards pool wants convoys first when they are short",
        gap: "a convoy line closed once the free convoys cover the need again" },
    // trade: both rules stand aside themselves while the trade judgement runs
    Domain { lane: "import_budget", owner: "tick:trade", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_auto_import"],
        reason: "raises the automatic import budget again after the civilian factories moved; it stands aside while the trade judgement runs",
        gap: "the game's automatic import budget kept at the plan's after bombing or a lost state" },
    Domain { lane: "resources", owner: "tick:trade", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_auto_import"],
        reason: "covers resource deficits by the automatic import; it stands aside while the trade judgement runs",
        gap: "resource deficits covered by the automatic import without the trade judgement" },
    // one air owner: the core's air lane bases the wings and flies them over the units lane's
    // operations (exec_air). The tick's deciders of the same missions are switched off; the lanes
    // that do what it does not run as its delegates.
    Domain { lane: "air_plan", owner: "core:air", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_air_mission", "hoi4_air_rebase", "hoi4_air_hold", "hoi4_air_assign"],
        reason: "flies the plan's air entries and the default war missions: the air lane bases and flies every wing over the operations' regions",
        gap: "the plan's named air entries (a wing kept on a region the operations do not name) are not flown" },
    Domain { lane: "air_idle", owner: "core:air", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_air_hold", "hoi4_air_mission"],
        reason: "trains or holds a wing with no mission at peace: the air lane trains standing-by wings while the fuel covers an operation's deadline",
        gap: "a trained wing held at the game's training maximum" },
    Domain { lane: "air_superiority", owner: "core:air", when: CoreWhen::Core, ruling: Competing,
        sends: &["hoi4_air_mission"],
        reason: "sends fighters to the front region where the enemy's air superiority is highest: the air lane sends the fighters first where the region read shows the enemy ahead",
        gap: "" },
    Domain { lane: "air_reserve", owner: "core:air", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_air_wing_create"],
        reason: "makes wings from planes in the reserve: the air lane only bases and flies wings",
        gap: "wings made from planes that stand in the reserve" },
    Domain { lane: "air_attach", owner: "core:air", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_air_attach"],
        reason: "attaches close support and cover wings to the attacking armies: the air lane leaves attached wings to their armies",
        gap: "wings attached to the armies they support" },
    Domain { lane: "volunteers", owner: "core:air", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_air_rebase", "hoi4_air_mission"],
        reason: "sends air volunteers to another country's bases and their missions there: the air lane flies own bases only",
        gap: "air volunteers based abroad and flying there" },
    Domain { lane: "airborne", owner: "core:air", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_air_rebase", "hoi4_air_wing_create"],
        reason: "makes and bases the transport wings of a paradrop: the air lane gives transports no mission",
        gap: "transport wings made and based for a paradrop" },
    // one template owner: the templates lane edits the plan's templates; these field and clean
    Domain { lane: "formations", owner: "tick:templates", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_template_edit", "hoi4_division_disband"],
        reason: "disbands or retrains a weak template fielded, by the plan's disband list: the templates lane only edits templates",
        gap: "weak formations disbanded or retrained" },
    Domain { lane: "template_cleanup", owner: "tick:templates", when: CoreWhen::Core, ruling: Delegate,
        sends: &["hoi4_template_delete", "hoi4_template_rename"],
        reason: "deletes or renames unused templates by the plan's cleanup rows: the templates lane does not",
        gap: "unused templates deleted or renamed" },
];

/// A core lane that decides the lines of one KIND of a tool another family names: the tool is
/// shared (production lines), the owner is the line's kind (a naval line is the dockyards'
/// whatever the tool is called).
pub struct LineKind {
    pub lane: &'static str,
    pub tools: &'static [&'static str],
    /// the family whose owner decides these lines
    pub family: &'static str,
}

/// THE LINE KINDS of the shared tools.
pub const LINE_KINDS: &[LineKind] = &[LineKind {
    lane: "dockyards",
    tools: &[
        "hoi4_production_add",
        "hoi4_production_set",
        "hoi4_production_remove",
    ],
    family: "dockyards",
}];

/// The owner of one ORDER: by its lane's line kind where the lane has one for the tool, else by
/// the tool's family ([`owner_of`]).
pub fn owner_of_order(lane: &str, tool: &str, facts: Facts) -> Option<String> {
    if let Some(k) = LINE_KINDS
        .iter()
        .find(|k| k.lane == lane && k.tools.contains(&tool))
    {
        if let Some(f) = FAMILIES.iter().find(|f| f.name == k.family) {
            return Some(owner(f, facts));
        }
    }
    owner_of(tool, facts)
}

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
    if let Some(lane) = producer.strip_prefix("tick:") {
        // a competing lane decides nothing its owner decides: none of its orders goes out
        if let Some(d) = switched_off(lane, facts) {
            return Err(
                json!({"fault": "ownership_violation", "family": family_of(tool).map(|f| f.name),
                "tool": tool, "owner": d.owner, "producer": producer,
                "why": format!("{producer} is switched off: {} owns its domain ({})", d.owner, d.reason)}),
            );
        }
        // a delegate's own orders go out under its owner's name
        if delegate_of(lane, facts).is_some_and(|d| d.sends.contains(&tool)) {
            return Ok(());
        }
    }
    let Some(f) = family_of(tool) else {
        return Ok(());
    };
    let owner = owner(f, facts);
    let engine = |s: &str| s.split(':').next().unwrap_or("").to_string();
    if engine(&owner) == engine(producer) {
        return Ok(());
    }
    Err(
        json!({"fault": "ownership_violation", "family": f.name, "tool": tool, "owner": owner,
        "producer": producer,
        "why": format!("{tool} is of the {} family, owned by {owner}; {producer} may not send it", f.name)}),
    )
}

/// The domain row of a tick lane switched off under `facts` (None: the lane runs).
pub fn switched_off(lane: &str, facts: Facts) -> Option<&'static Domain> {
    DOMAINS
        .iter()
        .find(|d| d.lane == lane && d.ruling == Competing && d.when.holds(facts))
}

/// The domain row of a tick lane that runs as its owner's delegate under `facts` (None: the lane
/// owns its own domain, or is switched off).
pub fn delegate_of(lane: &str, facts: Facts) -> Option<&'static Domain> {
    DOMAINS
        .iter()
        .find(|d| d.lane == lane && d.ruling == Delegate && d.when.holds(facts))
}

/// The day row of the switched-off lanes among `lanes` (the tick's names): each with its owner
/// and its gap. None when nothing is switched off.
pub fn switched_off_row(lanes: &[&str], facts: Facts) -> Option<Value> {
    let row = |ruling: Ruling| -> Vec<Value> {
        DOMAINS
            .iter()
            .filter(|d| d.ruling == ruling && d.when.holds(facts) && lanes.contains(&d.lane))
            .map(|d| json!({"lane": d.lane, "owner": d.owner, "reason": d.reason, "gap": d.gap}))
            .collect()
    };
    let (off, delegates) = (row(Competing), row(Delegate));
    (!off.is_empty() || !delegates.is_empty()).then(|| json!({"kind": "ownership_switched_off",
        "lanes": off, "delegates": delegates,
        "why": "tick lanes whose owner decides the same thing are switched off (kept, not deleted, until the owner is validated live); a lane that does what its owner does not yet runs as the owner's delegate"}))
}

/// The table as one row (the run's start): every family's owner, every resource's spenders by
/// engine and the switched-off tick lanes under `facts`.
pub fn table(facts: Facts) -> Value {
    let families: serde_json::Map<String, Value> = FAMILIES
        .iter()
        .map(|f| (f.name.to_string(), json!(owner(f, facts))))
        .collect();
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
    let lanes = |ruling: Ruling| -> Vec<Value> {
        DOMAINS
            .iter()
            .filter(|d| d.ruling == ruling && d.when.holds(facts))
            .map(|d| json!({"lane": d.lane, "owner": d.owner}))
            .collect()
    };
    json!({"kind": "ownership", "families": families, "resources": resources,
        "switched_off": lanes(Competing), "delegates": lanes(Delegate), "conflicts": conflicts(facts)})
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

    const HOSTED: Facts = Facts {
        core: true,
        units_hosted: true,
        production_rows: false,
    };

    /// The pools and the army orders are rows of one table; without the core everything is the
    /// tick's.
    #[test]
    fn the_pools_and_the_army_orders_are_rows_of_one_table() {
        assert_eq!(
            owner_of("hoi4_army_front", HOSTED).as_deref(),
            Some("core:units")
        );
        assert!(check("tick:war", "hoi4_army_front", HOSTED).is_err());
        assert!(check("core:units", "hoi4_army_front", HOSTED).is_ok());
        assert_eq!(
            owner_of("hoi4_research_start", HOSTED).as_deref(),
            Some("core:research")
        );
        let rows = Facts {
            production_rows: true,
            ..HOSTED
        };
        // the plan's production rows are the factories pool's prior: the core still decides
        assert_eq!(
            owner_of("hoi4_production_set", rows).as_deref(),
            Some("core:factories")
        );
        assert!(check("tick:production", "hoi4_production_set", rows).is_err());
        // the dockyards too, rows or not (the rows' hulls are the core lane's wants)
        assert_eq!(
            owner_of("hoi4_naval_production_add", rows).as_deref(),
            Some("core:dockyards")
        );
        let none = Facts::default();
        for f in FAMILIES {
            for t in f.tools {
                assert!(check("tick:any", t, none).is_ok(), "{t}");
            }
        }
        assert_eq!(
            owner_of("hoi4_army_state", HOSTED),
            None,
            "a read has no owner"
        );
        let f = Facts::of(
            &json!({"executor": {"core": true}, "production": [{"id": "x"}]}),
            false,
        );
        assert_eq!(
            f,
            Facts {
                core: true,
                units_hosted: false,
                production_rows: true
            }
        );
    }

    /// Every family names one owner, every tool is in one family; the conflicts under the hosted
    /// core are the resources both engines spend.
    #[test]
    fn the_table_names_one_owner_each_and_the_cross_engine_spenders() {
        let t = table(HOSTED);
        assert_eq!(t["families"].as_object().unwrap().len(), FAMILIES.len());
        let c: Vec<String> = conflicts(HOSTED)
            .iter()
            .map(|r| r["resource"].as_str().unwrap().to_string())
            .collect();
        for r in [
            "political_power",
            "command_power",
            "army_experience",
            "input_route",
        ] {
            assert!(c.contains(&r.to_string()), "{r}: {c:?}");
        }
        assert!(!c.contains(&"research_slots".to_string()));
        assert!(
            conflicts(Facts::default()).is_empty(),
            "one engine: no cross-engine spender"
        );
        let mut names: Vec<&str> = FAMILIES
            .iter()
            .flat_map(|f| f.tools.iter().copied())
            .collect();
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

    /// The consolidation groups: under the hosted core a tick lane whose owner decides the same
    /// thing is switched off with a row naming its owner; a lane that does what its owner does
    /// not yet runs as its delegate; without the core nothing is either.
    #[test]
    fn competing_tick_lanes_are_switched_off_under_the_hosted_core() {
        assert_eq!(
            switched_off("idle_armies", HOSTED).map(|d| d.owner),
            Some("core:units")
        );
        assert_eq!(
            switched_off("stockpile", HOSTED).map(|d| d.owner),
            Some("core:factories")
        );
        assert_eq!(
            switched_off("convoys", HOSTED).map(|d| d.owner),
            Some("core:dockyards")
        );
        assert!(
            switched_off("import_budget", HOSTED).is_none(),
            "a delegate runs"
        );
        assert_eq!(
            delegate_of("import_budget", HOSTED).map(|d| d.owner),
            Some("tick:trade")
        );
        assert_eq!(
            switched_off("air_idle", HOSTED).map(|d| d.owner),
            Some("core:air")
        );
        assert_eq!(
            delegate_of("air_attach", HOSTED).map(|d| d.owner),
            Some("core:air")
        );
        assert_eq!(
            delegate_of("naval_queue", HOSTED).map(|d| d.owner),
            Some("core:dockyards")
        );
        assert_eq!(
            delegate_of("template_cleanup", HOSTED).map(|d| d.owner),
            Some("tick:templates")
        );
        assert_eq!(
            switched_off("air_plan", HOSTED).map(|d| d.owner),
            Some("core:air"),
            "the core's air lane flies the missions"
        );
        assert!(
            switched_off("war", HOSTED).is_none(),
            "a lane with its own family runs"
        );
        let rows = Facts {
            production_rows: true,
            ..HOSTED
        };
        assert_eq!(
            switched_off("stockpile", rows).map(|d| d.owner),
            Some("core:factories"),
            "one writer of military lines, rows or not"
        );
        assert_eq!(
            switched_off("dockyards", rows).map(|d| d.owner),
            Some("core:dockyards"),
            "one writer of the dockyards, rows or not"
        );
        assert!(delegate_of("naval_queue", rows).is_none());
        let no_units = Facts {
            units_hosted: false,
            ..HOSTED
        };
        assert!(switched_off("idle_armies", no_units).is_none());
        for d in DOMAINS {
            assert!(
                switched_off(d.lane, Facts::default()).is_none(),
                "{}",
                d.lane
            );
            assert!(
                delegate_of(d.lane, Facts::default()).is_none(),
                "{}",
                d.lane
            );
            assert!(!d.reason.is_empty(), "{}: every ruling says why", d.lane);
            assert!(
                d.ruling == Competing || !d.gap.is_empty(),
                "{}: a delegate says what it does for its owner",
                d.lane
            );
        }
        let row = switched_off_row(&["air_attach", "stockpile", "trade"], HOSTED).unwrap();
        assert_eq!(row["lanes"].as_array().unwrap().len(), 1, "{row}");
        assert_eq!(row["delegates"].as_array().unwrap().len(), 1, "{row}");
        assert_eq!(row["delegates"][0]["owner"], json!("core:air"), "{row}");
        assert!(switched_off_row(&["trade"], HOSTED).is_none());
        let t = table(HOSTED);
        assert_eq!(
            t["switched_off"].as_array().unwrap().len() + t["delegates"].as_array().unwrap().len(),
            DOMAINS.len()
        );
    }

    /// At the tick's exit a delegate's orders pass under its owner's name (also an order of a
    /// family the core owns, as the naval queue's line change); every order of a competing lane
    /// is refused, naming its owner.
    #[test]
    fn delegates_pass_the_exit_and_competing_lanes_are_refused() {
        for d in DOMAINS {
            let producer = format!("tick:{}", d.lane);
            match d.ruling {
                Delegate => {
                    for t in d.sends {
                        assert!(check(&producer, t, HOSTED).is_ok(), "{} {t}", d.lane);
                    }
                }
                Competing => {
                    for t in d
                        .sends
                        .iter()
                        .chain(["hoi4_production_add", "hoi4_air_mission"].iter())
                    {
                        let e = check(&producer, t, HOSTED).unwrap_err();
                        assert_eq!(e["owner"], json!(d.owner), "{} {t}", d.lane);
                        assert_eq!(e["fault"], json!("ownership_violation"));
                    }
                }
            }
        }
        // the same naval line change from a lane that is no delegate is the factories pool's
        assert!(check("tick:extras", "hoi4_production_set", HOSTED).is_err());
        // a delegate's order of another owner's family is still refused
        assert!(check("tick:naval_queue", "hoi4_research_start", HOSTED).is_err());
        // without the core the tick owns what it runs
        assert!(check("tick:stockpile", "hoi4_production_add", Facts::default()).is_ok());
    }

    /// The fleets have one owner: the tick's navy step.
    #[test]
    fn the_fleet_orders_are_the_navy_steps() {
        for t in [
            "hoi4_fleet_mission",
            "hoi4_fleet_region",
            "hoi4_fleet_create",
            "hoi4_fleet_admiral",
        ] {
            assert_eq!(owner_of(t, HOSTED).as_deref(), Some("tick:navy"), "{t}");
            assert!(check("tick:navy", t, HOSTED).is_ok());
        }
    }
    /// The posters of the core's lanes: every (lane, tool) an `Order::new("<lane>", .., "hoi4_..")`
    /// in the lane sources names must be owned by that lane (by its tool family or by its line
    /// kind) or delegated explicitly, under the facts that hand the core its pools. A lane that
    /// could post a tool it neither owns nor is delegated fails the build.
    #[test]
    fn every_core_lane_posts_only_what_it_owns_or_is_delegated() {
        let sources = [
            include_str!("exec_owner_lanes.rs"),
            include_str!("exec_air.rs"),
            include_str!("owners.rs"),
            include_str!("exec_pool.rs"),
            include_str!("exec_units/core_lane.rs"),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for src in sources {
            let src = src.split("#[cfg(test)]").next().unwrap_or(src);
            let mut rest = src;
            while let Some(i) = rest.find("Order::new(") {
                rest = &rest[i + "Order::new(".len()..];
                let head: String = rest.chars().take(400).collect();
                let head = head.trim_start();
                let Some(lane) = head.strip_prefix('"').and_then(|h| h.split('"').next()) else {
                    continue;
                };
                let window = head.split("Order::new(").next().unwrap_or(head);
                let Some(t) = window.find("\"hoi4_") else {
                    continue;
                };
                let tool: String = window[t + 1..].chars().take_while(|c| *c != '"').collect();
                seen.insert((lane.to_string(), tool));
            }
        }
        assert!(seen.len() >= 5, "the posters were found: {seen:?}");
        let facts = Facts {
            core: true,
            units_hosted: true,
            production_rows: false,
        };
        for (lane, tool) in &seen {
            // `owners` is the tick's pool label (doctrines, focus): its orders leave through the
            // tick's own exit (`check`), not the core's gate
            if lane == "owners" {
                continue;
            }
            let Some(own) = owner_of_order(lane, tool, facts) else {
                continue;
            };
            let mine = own == format!("core:{lane}");
            let delegated = DOMAINS.iter().any(|d| {
                d.lane == lane.as_str()
                    && d.ruling == Delegate
                    && d.owner == own
                    && d.sends.contains(&tool.as_str())
            });
            assert!(
                mine || delegated,
                "core lane {lane} posts {tool}, owned by {own}: neither its own nor delegated"
            );
        }
        assert!(
            seen.contains(&("dockyards".to_string(), "hoi4_production_add".to_string())),
            "{seen:?}"
        );
    }

    /// The measured fault's shape: the dockyards lane's convoy line is its own by the line's kind.
    #[test]
    fn a_naval_line_is_the_dockyards_by_its_kind_not_the_tools_name() {
        assert_eq!(
            owner_of("hoi4_production_add", HOSTED).as_deref(),
            Some("core:factories")
        );
        assert_eq!(
            owner_of_order("dockyards", "hoi4_production_add", HOSTED).as_deref(),
            Some("core:dockyards")
        );
        assert_eq!(
            owner_of_order("factories", "hoi4_production_add", HOSTED).as_deref(),
            Some("core:factories")
        );
        let rows = Facts {
            production_rows: true,
            ..HOSTED
        };
        assert_eq!(
            owner_of_order("dockyards", "hoi4_production_set", rows).as_deref(),
            Some("core:dockyards")
        );
    }
}
