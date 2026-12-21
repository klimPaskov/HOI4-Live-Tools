//! The unit lane: one game hour, picture in, orders out (the per-hour flow of mod.rs). Its
//! memory ([`UnitsMemory`]) is the ledger, the previous allocation and front signature, and the
//! operations; nothing else carries over between hours.
//!
//! Extra reads it declares (`Lane::extra_reads`):
//! - `hoi4_supply {}` every hour: per-division rows (the `supply` section is the summary);
//! - `hoi4_province_graph {"states": [...]}` once per new set of front states (map files);
//! - `hoi4_encirclement_candidates {"enemy": [...]}` while an operation exploits;
//! - `hoi4_weather {"states": [...]}` once a game day for the axis states.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use serde_json::{json, Value};

use super::alloc::{self, AllocParams, Allocation, Hops, StructOrder, Task};
use super::control::{self, ControlParams, Ledger, OpIntents};
use super::core_draft::{GameHour, Order, Outcome, Picture, DAY};
use super::front::{FrontModel, FrontParams};
use super::odds::GroundRules;
use super::ops::{self, Kind, Operation, Phase};
use super::theatre::{self, SeaOp, TheatreParams};
use super::world::{TemplateBook, World};

pub const SECTIONS: &[&str] = &["clock", "armies", "wars", "battles", "divisions"];

/// What each method needs proven before it is offered (capability gating). The executor keeps
/// the table of proven capabilities; the lane reads it from the plan (`units.capabilities_proven`)
/// or the picture extra `capabilities {}` ({proven: [...]}).
pub const METHODS: &[(&str, &[&str])] = &[
    (
        "pockets",
        &[
            "hourly_unit_control",
            "army_move_direct",
            "army_plan_execute",
        ],
    ),
    (
        "sea_landing",
        &["naval_invasion", "sea_control_read", "air_region_read"],
    ),
    ("paradrop", &["paradrop", "air_region_read"]),
    ("rail", &["strategic_redeploy"]),
    (
        "structure",
        &["army_merge", "army_detach", "army_group_create"],
    ),
    ("fallback", &["army_fallback"]),
    ("assign", &["army_assign"]),
];

/// None = no table yet (every method offered, each record says "unverified"); Some = the proven set.
pub fn proven(pic: &Picture, plan: &Value) -> Option<BTreeSet<String>> {
    let list = pic
        .extra_of("capabilities")
        .next()
        .map(|b| b["proven"].clone())
        .filter(Value::is_array)
        .or_else(|| {
            plan["units"]["capabilities_proven"]
                .as_array()
                .map(|a| Value::Array(a.clone()))
        })?;
    Some(
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
    )
}

/// Is the method offered, and if not, what is missing.
pub fn offered(method: &str, caps: &Option<BTreeSet<String>>) -> Result<(), Vec<&'static str>> {
    let Some(caps) = caps else { return Ok(()) };
    let need = METHODS
        .iter()
        .find(|m| m.0 == method)
        .map(|m| m.1)
        .unwrap_or(&[]);
    let missing: Vec<&'static str> = need
        .iter()
        .filter(|c| !caps.contains(**c))
        .copied()
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

#[derive(Clone, Debug, Default)]
pub struct UnitsMemory {
    /// battles running (id -> (enemy, our win chance predicted the hour it was first seen, the
    /// side winning at the last read)) and, per enemy at war, its ended battles as (won by us,
    /// predicted): the side value's evidence ([`side_book`])
    pub battle_book: BTreeMap<i64, (String, f64, Option<bool>)>,
    pub side_ended: BTreeMap<String, Vec<(bool, f64)>>,
    /// the side estimate's sim answers per country (foe_side.rs)
    pub foe: super::foe_side::FoeBook,
    /// the recovery pass's open faults and detector clocks ([`super::recover`])
    pub recovery: super::recover::Recovery,
    /// where each division stands this hour and the state it marches to (from the world read):
    /// a hold counts only divisions physically on its state or on the way there
    pub div_at: BTreeMap<String, (Option<super::world::StateId>, Option<super::world::StateId>)>,
    /// neighbours whose dated declaration came within its preparation and march lead: their
    /// borders are screened at the war need until the war comes (kept once in: a border filled
    /// to its need shortens the march and must not drop the screen it stands on)
    pub war_due: BTreeSet<String>,
    pub ledger: Ledger,
    pub alloc: Option<Allocation>,
    pub ops: Vec<Operation>,
    pub sea: BTreeMap<String, SeaOp>,
    pub graph_states: BTreeSet<u32>,
    /// the last own-states read (centres, infrastructure) and its hour: asked once a game day
    /// the last states reads (own, and each enemy at war: centres, victory points, controllers)
    /// (by read key: a picture carrying only some of the day's states reads keeps the others; a
    /// live bed's war hour judged the group's executing arrow at Warsaw ended, the enemy's
    /// states read being absent from that hour)
    pub states_bodies: BTreeMap<String, std::sync::Arc<Value>>,
    /// structure orders held at war because they would strip a border (reported, then cleared)
    pub held_structure: Vec<String>,
    /// the armies of the operations' groups in the last hour: an operation ended this hour (by
    /// its assessment) is fought again the next by a new one; no division leaves its group between
    pub group_armies: BTreeSet<String>,
    /// operations whose structure had settled in the last hour (a group plan of theirs covers
    /// every present army in its group and no structure order naming one is pending or unshown):
    /// Prepare's start gate (ops::OpParams::settled)
    pub settled_ops: BTreeSet<String>,
    /// the divisions the operations claim this hour to close, wall or reduce a pocket (their
    /// moves pass the group-plan guard)
    pub pocket_claimed: BTreeSet<String>,
    /// the direct division orders beside the plans (breakthrough, reduce, rescue, plug) in force
    pub micro: super::micro::Memory,
    /// the diplomacy read's sides (never screened; our war goals' targets) and its hour
    pub sides: Option<(BTreeSet<String>, BTreeSet<String>)>,
    pub sides_day: Option<GameHour>,
    /// each standing defence event (kind, state) and the hour it was first seen
    pub defend_seen: BTreeMap<(String, super::world::StateId), GameHour>,
    /// divisions a defence named that control could not order (in no army, in a standing group
    /// plan), with the hour: the next answer goes around them (defend::DefendParams::failed)
    pub defend_held: BTreeMap<String, GameHour>,
    pub states_day: Option<GameHour>,
    pub weather_day: Option<GameHour>,
    pub structure_day: Option<GameHour>,
    /// each group's mobile army on the main axis (the last structure pass's `mobile_army` plan)
    pub mobile_armies: BTreeSet<String>,
    /// the mobile armies whose own offensive reads with divisions (`attacking_armies`, the
    /// hour's rules): the emit guard's `attacking`
    pub attacking_armies: BTreeSet<String>,
    /// the attacking armies of a group plan holding covers (`lines::covers_by_allocation`): each
    /// attacks by its own front and arrow, so the emit guard lets their own orders pass
    pub split_attackers: BTreeSet<String>,
    /// the armies the last structure pass saw: a changed set (armies created, merged, lost) is
    /// structured again at once, not a day later
    pub structure_armies: BTreeSet<String>,
    /// the armies the last structure pass (for `structure_armies`) still had an allowed order
    /// for: an army outside it has nothing left the structure may do for it
    pub structure_wants: Option<BTreeSet<String>>,
    /// the front task map of the last hour ([`alloc::front_tasks`]): a division moved off its
    /// group front for a defence answer keeps its task and rejoins when the answer ends
    pub front_home: BTreeMap<String, alloc::FrontTask>,
    /// the hour an active land operation was first seen at war with no army group to fight it
    pub ungrouped_since: Option<GameHour>,
    /// army -> (hour its attack was stopped for supply, the supply then; the supply standing did
    /// not raise, once judged): a stop for supply stands only while it refills
    pub supply_stops: BTreeMap<String, (GameHour, f64, Option<f64>)>,
    pub last_divs: usize,
    /// hoi4_front_plan's routes and second lines, and the enemy set it was read for
    pub front_plan: theatre::FrontPlanRead,
    pub front_plan_for: BTreeSet<String>,
    /// the game's planning defines in use (read once a run; vanilla until the read answers) and
    /// the hour they were last asked for while unanswered
    pub planning: Option<ops::PlanningFigure>,
    pub defines_asked: Option<GameHour>,
    /// the odds' ground rules came from a defines answer (else vanilla, said once)
    pub ground_read: bool,
    pub ground_said: bool,
    /// the province graph as read (kept: the map does not change) and every own state the own
    /// states read listed: the land links of our territory (the disconnected stretch)
    pub graph: super::stretch::Graph,
    /// the province graph's rows as read (terrain, neighbours, rivers, forts), kept so every
    /// hour's world knows each state's provinces, not only those asked this hour
    pub graph_rows: BTreeMap<u32, Value>,
    pub own_read: BTreeSet<u32>,
    /// stretches split off already reported (operation and states)
    pub stretch_rows: BTreeSet<String>,
    /// the formed covers of the last structure pass (alloc::cover_armies): kept out of the
    /// structure while any of their divisions is still held
    pub cover_armies: BTreeSet<String>,
    /// each stretch's holding army, kept once chosen (until the stretch is reconnected or lost,
    /// or the army is gone), and the own states with a port (the graph's and the states read's)
    pub stretch_holders: super::stretch::Kept,
    /// each cut-off part's hold need by the hour read (the last game day's): a need that dips
    /// within a day frees no division for the part's attack
    pub part_need: BTreeMap<String, BTreeMap<GameHour, usize>>,
    /// the holders being formed (their divisions ordered into an army of their own)
    pub stretch_forming: super::stretch::Forming,
    /// every stretch's cover as last read (the declaration check's input, `units:coverage:<TAG>`)
    pub stretch_cover: Vec<Value>,
    /// the plain war path's silenced rules: rule -> (orders it wanted, the hour of its last row)
    pub silenced: BTreeMap<String, (u64, Option<GameHour>)>,
    /// at war: rule -> (orders sent, of them the war path's, its last cause) since `attribution_day`
    pub attribution: BTreeMap<String, (u64, u64, String)>,
    pub attribution_day: Option<GameHour>,
    pub ports: super::stretch::Ports,
    /// the strategist's directives as priors, their acks, answers and the daily picture
    pub directives: super::directives::Steer,
    /// army creations posted (hour, state): the layout's day bound and its unsettled count
    pub creates: Vec<(GameHour, super::world::StateId)>,
    /// states whose waiting divisions were reported (once each)
    pub layout_waits: BTreeSet<super::world::StateId>,
    /// capitulations answered, operations ended by them, groups released ([`super::capitulation`])
    pub cap: super::capitulation::CapState,
    /// the hour the structure was last rebuilt after `structure_not_formed` stood its rebuild days
    pub structure_rebuilt: Option<GameHour>,
}

/// One hour's report (one `[units]` row in native.stderr and the live feed's groups).
#[derive(Clone, Debug, Default)]
pub struct HourReport {
    pub orders: Vec<Order>,
    /// decision records (chosen, reason, value, rejected alternatives, assumptions): the
    /// commander's log; the schema is the decision record's, these rows carry its fields
    pub records: Vec<Value>,
    pub ms: BTreeMap<&'static str, f64>,
    pub json: Value,
    /// rows for the core's memory: `units:coverage:<TAG>` (the declaration rule's input)
    pub writes: Vec<(String, Value)>,
    /// the orders of the group's war path (the diagnostic `units.diagnostic_group_only` sends only
    /// these): the group's own orders, the structure that forms it (only its group and joins at
    /// war), the stretch's holder
    pub war_path: BTreeSet<String>,
    /// the player is at war this hour (the attribution rows count the orders sent at war)
    pub at_war: bool,
}

/// The diagnostic plain war path (`units.diagnostic_group_only`, default off: the full lane).
pub fn group_only(plan: &Value) -> bool {
    plan["units"]["diagnostic_group_only"].as_bool() == Some(true)
}

/// The plan's dated declarations: (target, hour).
fn declare_rows(plan: &Value) -> impl Iterator<Item = (String, GameHour)> + '_ {
    plan["diplomacy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["action"].as_str() == Some("declare"))
        .filter_map(|r| {
            Some((
                r["target"].as_str()?.to_string(),
                crate::plan_predicate::date_hour(r["expect"].as_str()?)?,
            ))
        })
}

/// The rule an order came from, for the silenced rows (its tool, and the head of its cause).
pub fn rule_of(o: &Order) -> String {
    let head: String = o
        .cause
        .split([':', ' ', '|'])
        .next()
        .unwrap_or("")
        .chars()
        .take(40)
        .collect();
    format!("{}:{head}", o.tool.trim_start_matches("hoi4_"))
}

pub struct UnitsLane {
    pub mem: UnitsMemory,
    pub book: TemplateBook,
    pub rules: GroundRules,
    /// countries a refused declaration asked us to guard against (`intent:guard:<TAG>` rows):
    /// their segments are held at their war need even in peace
    pub guards: BTreeSet<String>,
    /// countries the next declaration's war would bring in (`intent:joins:<TAG>` rows, written by
    /// the declaration check from the war-risk read): due with that war
    pub joiners: BTreeSet<String>,
    /// army -> the supply lane's day row (`supply:armies`) where its starving divisions have a
    /// corrective action ordered that acts inside the operation: a supply stop does not hold them
    pub supply_answered: BTreeMap<String, Value>,
    /// the supply lane's `supply:axes` (operation -> own border state -> spare divisions carried),
    /// set on the world each pass: the closing arm aims where its supply carries
    pub supply_axes: BTreeMap<String, BTreeMap<super::world::StateId, Option<i64>>>,
}

impl Default for UnitsLane {
    fn default() -> Self {
        UnitsLane {
            mem: UnitsMemory::default(),
            book: TemplateBook::default(),
            rules: GroundRules::vanilla(),
            guards: BTreeSet::new(),
            joiners: BTreeSet::new(),
            supply_answered: BTreeMap::new(),
            supply_axes: BTreeMap::new(),
        }
    }
}

/// A small evaluator of the execute conditions the plan rows use: `at_war_with:TAG`,
/// `controls_state:N`, `{all: [...]}`, `{any: [...]}`, `true`/`false`; anything else is
/// undecided here (None: the operation waits; the executor's predicate module decides it upstream and
/// writes `units.go.<op id>` into the plan's overrides).
pub fn go_of(cond: &Value, w: &World, plan: &Value, op: &str) -> Option<bool> {
    if let Some(b) = plan["units"]["go"][op].as_bool() {
        return Some(b);
    }
    eval(cond, w)
}

fn eval(c: &Value, w: &World) -> Option<bool> {
    match c {
        Value::Null => Some(true),
        Value::Bool(b) => Some(*b),
        Value::String(s) => {
            if let Some(t) = s.strip_prefix("at_war_with:") {
                Some(w.enemies.contains(t))
            } else if let Some(n) = s.strip_prefix("controls_state:") {
                n.parse::<u32>().ok().map(|n| w.is_own(n))
            } else if let Some(t) = s.strip_prefix("capitulated:") {
                Some(w.capitulated.contains(t))
            } else if let Some(d) = s.strip_prefix("date >=") {
                crate::plan_predicate::date_hour(d).map(|at| w.hour >= at)
            } else {
                None
            }
        }
        Value::Array(a) => all(a.iter(), w),
        Value::Object(o) => {
            if let Some(a) = o.get("all").and_then(Value::as_array) {
                all(a.iter(), w)
            } else if let Some(a) = o.get("any").and_then(Value::as_array) {
                let v: Vec<Option<bool>> = a.iter().map(|x| eval(x, w)).collect();
                if v.contains(&Some(true)) {
                    Some(true)
                } else if v.iter().all(|x| *x == Some(false)) {
                    Some(false)
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The cover side of the command structure: `sides` the structure's border sides
/// (`structure_sides`), `due` the borders of a war due and of the war's joiners, `groups` the
/// groups every army of which (with divisions) is on the cover side (`alloc::army_sides`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Cover {
    pub sides: BTreeMap<u32, alloc::Side>,
    pub due: BTreeSet<String>,
    pub groups: BTreeSet<String>,
}

impl Cover {
    pub(crate) fn of(w: &World, sides: BTreeMap<u32, alloc::Side>, due: BTreeSet<String>) -> Cover {
        let by_army = alloc::army_sides(w, &sides);
        let groups = w
            .groups
            .iter()
            .filter(|g| {
                let mut armies = g
                    .armies
                    .iter()
                    .filter(|a| {
                        w.army_index
                            .get(*a)
                            .is_some_and(|i| !w.armies[*i].divs.is_empty())
                    })
                    .peekable();
                armies.peek().is_some()
                    && armies.all(|a| by_army.get(a) == Some(&alloc::Side::Screen))
            })
            .map(|g| g.name.clone())
            .collect();
        Cover { sides, due, groups }
    }

    /// The borders a group stands on, per enemy: (its divisions there, the own states). A cover
    /// group (`covers`): every border of its side at war or due; any other group: borders at war.
    /// The writer of the group fronts and the release of fronts without an owner read this one map.
    pub(crate) fn borders<'a>(
        &self,
        w: &'a World,
        m: &'a FrontModel,
        group: &super::world::Group,
    ) -> BTreeMap<&'a str, (u32, BTreeSet<u32>)> {
        let covers = self.groups.contains(&group.name);
        let armies: Vec<&super::world::Army> = group
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .filter(|a| !a.divs.is_empty())
            .collect();
        let at_war = |s: &super::front::Segment| {
            s.relation == super::front::Relation::War && w.enemies.contains(&s.tag)
        };
        let mut by_tag: BTreeMap<&str, (u32, BTreeSet<u32>)> = BTreeMap::new();
        for s in m.segments.iter().filter(|s| {
            if covers {
                self.sides.get(&s.own_state) == Some(&alloc::Side::Screen)
                    && (at_war(s) || self.due.contains(&s.tag))
            } else {
                at_war(s)
            }
        }) {
            let n: u32 = armies
                .iter()
                .map(|a| a.states.get(&s.own_state).copied().unwrap_or(0))
                .sum();
            if n > 0 {
                let e = by_tag.entry(s.tag.as_str()).or_default();
                if e.1.insert(s.own_state) {
                    e.0 += n;
                }
            }
        }
        by_tag
    }

    /// The cover groups that stand on a border of their side at war or due: their front has an
    /// owner (the cover) and is never released as orphaned while they hold it.
    pub(crate) fn holding(&self, w: &World, m: &FrontModel) -> BTreeSet<String> {
        w.groups
            .iter()
            .filter(|g| self.groups.contains(&g.name) && !self.borders(w, m, g).is_empty())
            .map(|g| g.name.clone())
            .collect()
    }
}

/// NO COVER GROUP IN AN OPERATION (the invariant behind `group_tasks`' cover hold: a lost
/// campaign's operation took the cover group as its home group by the divisions it had on the
/// attacked border, and 34 cover divisions joined the offensive): a group plan for a cover group
/// is refused here, before any order is drawn from it; every refusal is counted
/// (`cover_group_in_operation` in the ledger) and said in a fault row once a day per group and
/// operation. An operation that needs cover divisions gets them reassigned out of the cover group
/// by the allocation, never by adopting the group.
pub(crate) fn refuse_cover_plans(
    gp: &mut super::lines::GroupPlans,
    cover: &Cover,
    ledger: &mut Ledger,
    hour: GameHour,
) -> Vec<Value> {
    let mut rows = Vec::new();
    let refused: Vec<(String, String)> = gp
        .plans
        .iter()
        .filter(|p| cover.groups.contains(&p.group))
        .map(|p| (p.group.clone(), p.op.clone()))
        .collect();
    if refused.is_empty() {
        return rows;
    }
    gp.plans.retain(|p| !cover.groups.contains(&p.group));
    let day = hour.div_euclid(DAY);
    for (group, op) in refused {
        let count = {
            let c = ledger
                .gate
                .entry("cover_group_in_operation".into())
                .or_insert((hour, 0, 0));
            c.1 += 1;
            c.1
        };
        let key = format!("cover_group_in_operation:{group}:{op}");
        if ledger.gate.get(&key).is_none_or(|d| d.0 != day) {
            ledger.gate.insert(key, (day, 0, 0));
            rows.push(json!({"kind": "fault", "fault": "cover_group_in_operation", "code": "cover_group_in_operation", "group": group, "operation": op,
                "hour": hour, "count": count, "reason": format!("{group} is a cover group: its plan in {op} is refused (its cover stays; the operation takes divisions out of it by the allocation, never the group)")}));
        }
    }
    rows
}

/// EVERY GROUP ON AN ENEMY'S BORDER AT WAR HAS A FRONT (a live war bed: a group of two cover
/// armies, 27 divisions, stood on the second enemy's border for its whole war with no front and
/// no task; group plans take only groups with an attacking army, and the cover holds were given
/// to none of its armies). A group in no group plan whose divisions stand on a border at war, with
/// no front of its own or of any of its armies in the read and none ordered this hour, holds the
/// border of the enemy most of them face: one group front over those states. Still without a front
/// a day after it was first seen so, one fault row a day names why (the order unread, refused, or
/// another order holding it).
///
/// A COVER GROUP HOLDS ITS COVER, NEVER THE ATTACK (a lost campaign: the cover armies, grouped by
/// side, stood on a few states of the attacked enemy's border in the war's first hour, the second
/// enemy not yet at war; they were fronted against the attacked enemy, the operation then took
/// the group, and the second enemy's border kept 6 of 21 and lost three states): a group of the
/// cover side (`Cover::groups`) holds every border of its side at war or due, from the states it
/// stands on there, one group front against all of them.
pub(crate) fn group_tasks(
    w: &World,
    m: &FrontModel,
    gp: &[super::lines::GroupPlan],
    cover: &Cover,
    ledger: &mut Ledger,
    hour: GameHour,
    now: &[Order],
) -> (Vec<Order>, Vec<Value>) {
    let (mut orders, mut records) = (Vec::new(), Vec::new());
    for g in &w.groups {
        let armies: Vec<&super::world::Army> = g
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .filter(|a| !a.divs.is_empty())
            .collect();
        let idle_key = format!("untasked:{}", g.name);
        let planned = gp
            .iter()
            .any(|p| p.group == g.name || armies.iter().any(|a| p.armies.contains(&a.name)));
        let covers = cover.groups.contains(&g.name);
        // divisions of the group per enemy at war across (a cover group: per border of its side
        // at war or due), and the own states they stand on
        let by_tag = cover.borders(w, m, g);
        let fronted = g.orders.iter().any(|o| o.kind == "front")
            || armies
                .iter()
                .any(|a| a.orders.iter().any(|o| o.kind == "front"));
        if planned || fronted || by_tag.is_empty() {
            ledger.gate.remove(&idle_key);
            continue;
        }
        let Some((top, (_, top_states))) = by_tag
            .iter()
            .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.0.cmp(a.0)))
        else {
            continue;
        };
        let (tags, states): (Vec<&str>, BTreeSet<u32>) = if covers {
            (
                by_tag.keys().copied().collect(),
                by_tag.values().flat_map(|v| v.1.iter().copied()).collect(),
            )
        } else {
            (vec![*top], top_states.clone())
        };
        let tag = tags.join(",");
        let since = ledger.gate.entry(idle_key).or_insert((hour, 0, 0)).0;
        let objects: BTreeSet<String> = armies
            .iter()
            .map(|a| format!("army:{}", a.name))
            .chain([format!("army_group:{}", g.name)])
            .collect();
        let other = now
            .iter()
            .find(|o| o.objects.iter().any(|x| objects.contains(x)));
        let key = format!("group:{}|hold_front", g.name);
        let own: Vec<u32> = states.iter().copied().collect();
        let cause = format!("group_task:{tag}:{own:?}");
        if other.is_none() && ledger.may_send_after(&key, &cause, hour, DAY) {
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key.clone(),
                control::Sent {
                    hour,
                    cause: cause.clone(),
                    state: control::SentState::Pending,
                    order_id: id.clone(),
                },
            );
            let against = if tags.len() == 1 {
                json!(tags[0])
            } else {
                json!(tags)
            };
            let args = json!({"army": g.name, "against": against, "own_states": own});
            let reason = if covers {
                format!("{} is a cover group with no front: it holds its cover of {tag} (at war or due)", g.name)
            } else {
                format!("{} stands on the border of {tag} at war in no group plan and with no front: it holds that border", g.name)
            };
            records.push(json!({"kind": "battle_line", "hour": hour, "chosen": "hoi4_army_front", "args": args, "group_task": if covers { "cover" } else { "hold" }, "group": g.name,
                "reason": reason}));
            orders.push(Order {
                id,
                lane: control::LANE,
                tool: "hoi4_army_front".into(),
                args,
                objects: vec![format!("army_group:{}", g.name)],
                cause,
                value: 3.0,
                expect: None,
                undoes: vec![],
            });
        }
        let day = hour.div_euclid(DAY);
        let fault_key = format!("untasked_fault:{}", g.name);
        if hour - since >= DAY && ledger.gate.get(&fault_key).is_none_or(|d| d.0 != day) {
            ledger.gate.insert(fault_key, (day, 0, 0));
            let why = match (other, ledger.sent.get(&key).map(|s| &s.state)) {
                (Some(o), _) => {
                    format!("another order holds it this hour ({} {})", o.tool, o.cause)
                }
                (None, Some(control::SentState::Refused(r))) => {
                    format!("its hold front was refused: {r}")
                }
                (None, Some(control::SentState::Pending)) => {
                    "its hold front was ordered and is not read back".to_string()
                }
                (None, Some(control::SentState::Applied)) => {
                    "its hold front was applied and the read shows no front".to_string()
                }
                (None, None) => "no hold front was ordered".to_string(),
            };
            records.push(json!({"kind": "fault", "fault": "group_untasked", "code": "group_untasked", "group": g.name, "hour": hour, "since": since,
                "against": tag, "own_states": own, "reason": format!("{} stands on the border of {tag} at war with no front a day on: {why}", g.name)}));
        }
    }
    (orders, records)
}

/// The cause of a stretch holder's front order (its operation and the states it covers).
/// The ledger object of a holder's formation order (the donor army, or the state created on).
fn key_object(from: &Option<String>, step: &super::stretch::Formation) -> String {
    match (from, step) {
        (Some(a), _) => format!("army:{a}"),
        (None, super::stretch::Formation::Create { state, .. }) => format!("state:{state}"),
        _ => String::new(),
    }
}

fn stretch_front_cause(st: &super::stretch::Stretch, front: &[u32]) -> String {
    format!("{}:stretch:{:?}", st.op, front)
}

/// A stretch holder's front stands: a front of the army over every state of the stretch, or a
/// front over part of it after our order over the whole stretch was applied (the game draws the
/// line where the border lets it; the same order is not sent again for that).
fn stretch_fronted(
    army: &super::world::Army,
    st: &super::stretch::Stretch,
    ledger: &Ledger,
) -> bool {
    let fronts = || army.orders.iter().filter(|o| o.kind == "front");
    if fronts().any(|o| st.states.iter().all(|s| o.states.contains(s))) {
        return true;
    }
    let whole: Vec<u32> = st.states.iter().copied().collect();
    let applied = ledger
        .sent
        .get(&format!("army:{}|stretch_front", army.name))
        .is_some_and(|s| {
            s.state == control::SentState::Applied
                && s.cause.split('|').next() == Some(stretch_front_cause(st, &whole).as_str())
        });
    applied && fronts().any(|o| o.states.iter().any(|s| st.states.contains(s)))
}

fn all<'a>(it: impl Iterator<Item = &'a Value>, w: &World) -> Option<bool> {
    let v: Vec<Option<bool>> = it.map(|x| eval(x, w)).collect();
    if v.contains(&Some(false)) {
        Some(false)
    } else if v.iter().all(|x| *x == Some(true)) {
        Some(true)
    } else {
        None
    }
}

/// An operation's armies are each in a group plan of its own (read in that plan's group), or
/// the last structure pass over the present armies (`wants`, None when it saw another army set)
/// had no allowed order naming the army: nothing is left the structure may do for them.
pub(crate) fn structure_covers(
    op: &str,
    present: &[&super::world::Army],
    gp: &[super::lines::GroupPlan],
    wants: Option<&BTreeSet<String>>,
) -> bool {
    present.iter().all(|a| {
        gp.iter().any(|p| {
            p.op == op && p.armies.contains(&a.name) && a.group.as_deref() == Some(p.group.as_str())
        }) || wants.is_some_and(|x| !x.contains(&a.name))
    })
}

impl UnitsLane {
    pub fn sections(&self) -> &'static [&'static str] {
        SECTIONS
    }

    /// The extra reads for this hour.
    pub fn extra_reads(&self, pic: &Picture) -> Vec<(String, Value)> {
        // per-division rows come from the snapshot's `divisions` section; the supply read only
        // when the server has no such section (an older server, the fallback builder)
        let mut out = Vec::new();
        if pic
            .body("divisions")
            .is_none_or(|d| !d["divisions"].is_array())
        {
            out.push(("hoi4_supply".to_string(), json!({})));
        }
        // front states from the wars body: the map facts of any not yet read
        if let Some(wars) = pic.body("wars") {
            let mut states: BTreeSet<u32> = BTreeSet::new();
            for key in [
                "enemy_held_adjacent_states",
                "threatened_own_states",
                "occupied_own_states",
            ] {
                for r in wars[key].as_array().into_iter().flatten() {
                    if let Some(s) = r["state_id"].as_u64() {
                        states.insert(s as u32);
                    }
                    for k in ["adjacent_own_states", "adjacent_hostile_states"] {
                        for s in r[k]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_u64)
                        {
                            states.insert(s as u32);
                        }
                    }
                }
            }
            for b in wars["borders"].as_array().into_iter().flatten() {
                for k in ["own_border_states", "neighbour_states"] {
                    for s in b[k]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                    {
                        states.insert(s as u32);
                    }
                }
            }
            // and every own state (the land links of our territory: a border stretch with no link
            // to the rest is held apart)
            states.extend(self.mem.own_read.iter().copied());
            let new: Vec<u32> = states.difference(&self.mem.graph_states).copied().collect();
            if !new.is_empty() {
                out.push(("hoi4_province_graph".into(), json!({"states": new})));
            }
        }
        // the front plan once per new set of enemies (routes for computed operations, second lines)
        if let Some(wars) = pic.body("wars") {
            let enemies: BTreeSet<String> = wars["wars"]["enemies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().or(e["tag"].as_str()).map(str::to_string))
                .collect();
            if !enemies.is_empty() && enemies != self.mem.front_plan_for {
                out.push(("hoi4_front_plan".into(), json!({"enemy": enemies})));
            }
        }
        // THE SUPPLY BOUND'S INPUTS (the allocation bounds each attacked stretch by what its supply
        // carries): the full supply read and the resources every hour a war is on or due
        let war_on = pic.body("wars").is_some_and(|b| {
            b["wars"]["enemies"]
                .as_array()
                .is_some_and(|e| !e.is_empty())
        });
        if war_on || !self.mem.war_due.is_empty() {
            out.push((
                super::theatre::SUPPLY_READ.to_string(),
                super::theatre::supply_read_args(),
            ));
            out.push(("hoi4_resources".into(), json!({})));
        }
        // the daily assessment's losses
        if self.mem.ops.iter().any(|o| {
            o.owns()
                && o.phase >= Phase::Breakthrough
                && o.assess.last_check.is_none_or(|h| pic.hour - h >= DAY)
        }) {
            out.push(("hoi4_war_stats".into(), json!({})));
        }
        // the exact statistics of fielded templates (mobile divisions are classed by them)
        out.extend(super::mobile::extra_reads(&self.book, pic));
        // both sides' divisions for the side value (FAIR: files and our own battles)
        out.extend(super::foe_side::extra_reads(
            &self.mem.foe,
            pic,
            self.mem.foe.player.as_deref(),
        ));
        // the game's own invasion readiness while a wave is drawn and not launched
        if self.mem.sea.values().any(|s| s.drawn && !s.launched) {
            out.push(("hoi4_invasion_gates".into(), json!({})));
        }
        let exploiting: BTreeSet<&String> = self
            .mem
            .ops
            .iter()
            .filter(|o| matches!(o.phase, Phase::Exploit | Phase::Close))
            .flat_map(|o| o.enemies.iter())
            .collect();
        if !exploiting.is_empty() {
            out.push((
                "hoi4_encirclement_candidates".into(),
                json!({"enemy": exploiting, "max_gap": 2}),
            ));
        }
        // the diplomacy read once a game day: who is never screened, whom a war is planned with
        if self.mem.sides_day.is_none_or(|d| pic.hour - d >= DAY) {
            out.push(("hoi4_diplomacy_state".into(), json!({})));
        }
        // own states' centres and infrastructure for the march time, once a game day
        if self.mem.states_day.is_none_or(|d| pic.hour - d >= DAY) {
            if let Some(tag) = pic
                .body("clock")
                .and_then(|c| c["player"].as_str().or(c["tag"].as_str()))
            {
                out.push((
                    "hoi4_states".into(),
                    json!({"query": tag, "owned_only": true, "limit": 1000}),
                ));
            }
            // each enemy at war and each target of an owned operation (one prepared in peace
            // included: its objective is chosen before the war): its states' victory points and
            // controllers (the objectives' value)
            let targets: BTreeSet<&String> = self
                .mem
                .ops
                .iter()
                .filter(|o| o.owns())
                .flat_map(|o| o.enemies.iter())
                .collect();
            let enemies: BTreeSet<String> = pic
                .body("wars")
                .and_then(|w| w["wars"]["enemies"].as_array().cloned())
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().map(str::to_string))
                .chain(targets.iter().map(|t| t.to_string()))
                .collect();
            // the operations' enemies first (a live bed at war with many countries read the first
            // 8 alphabetically: the target never, so its capital's victory points were unknown
            // and the objective fell back to a border state)
            let mut enemies: Vec<String> = enemies.into_iter().collect();
            enemies.sort_by_key(|e| !targets.contains(e));
            for e in enemies.into_iter().take(8) {
                out.push(("hoi4_states".into(), json!({"query": e, "limit": 300})));
            }
        }
        // the game's planning defines (mod-aware), once a run; asked again a game day later while
        // no answer came
        if (self.mem.planning.as_ref().is_none_or(|f| !f.read) || !self.mem.ground_read)
            && self.mem.defines_asked.is_none_or(|h| pic.hour - h >= DAY)
        {
            let names: Vec<&str> = ops::PLANNING_DEFINES
                .iter()
                .chain(super::odds::GROUND_DEFINES.iter())
                .copied()
                .collect();
            out.push(("hoi4_defines".into(), json!({"names": names})));
        }
        if self.mem.weather_day.is_none_or(|d| pic.hour - d >= DAY) {
            let axis: BTreeSet<u32> = self
                .mem
                .ops
                .iter()
                .filter(|o| o.owns())
                .flat_map(|o| {
                    o.axes
                        .iter()
                        .flat_map(|a| a.from_states.iter().chain(a.objectives.iter()).copied())
                })
                .take(64)
                .collect();
            if !axis.is_empty() {
                out.push(("hoi4_weather".into(), json!({"states": axis, "days": 14})));
            }
        }
        out
    }

    /// Whether this hour's extra reads asked for the defines (what `extra_reads` decided).
    fn defines_requested(&self, pic: &Picture) -> bool {
        self.mem.defines_asked.is_none_or(|h| pic.hour - h >= DAY)
    }

    /// Note that the reads were made (the core calls it after building the picture).
    pub fn reads_made(&mut self, pic: &Picture) {
        for g in pic.extra_of("hoi4_province_graph") {
            for p in g["provinces"].as_array().into_iter().flatten() {
                if let Some(s) = p["state_id"].as_u64() {
                    self.mem.graph_states.insert(s as u32);
                }
            }
            super::stretch::keep(&mut self.mem.graph, &mut self.mem.ports, g);
            for p in g["provinces"].as_array().into_iter().flatten() {
                if let Some(id) = p["province"].as_u64() {
                    self.mem.graph_rows.insert(id as u32, p.clone());
                }
            }
            // a state asked and answered with no province is read too (never asked again)
            if let Some(a) = g["states"].as_array() {
                self.mem
                    .graph_states
                    .extend(a.iter().filter_map(|x| x.as_u64().map(|v| v as u32)));
            }
        }
        for (k, b) in pic
            .extra
            .iter()
            .filter(|(k, _)| k.starts_with("hoi4_states ") && k.contains("owned_only"))
        {
            let _ = k;
            let rows = || {
                b["states"]
                    .as_array()
                    .or_else(|| b["rows"].as_array())
                    .into_iter()
                    .flatten()
            };
            let ids: BTreeSet<u32> = rows()
                .filter_map(|r| {
                    r["state_id"]
                        .as_u64()
                        .or_else(|| r["id"].as_u64())
                        .map(|v| v as u32)
                })
                .collect();
            self.mem.ports.base.extend(
                rows()
                    .filter(|r| {
                        r["buildings"]["naval_base"]
                            .as_f64()
                            .is_some_and(|l| l > 0.0)
                    })
                    .filter_map(|r| {
                        r["state_id"]
                            .as_u64()
                            .or_else(|| r["id"].as_u64())
                            .map(|v| v as u32)
                    }),
            );
            if !ids.is_empty() {
                self.mem.own_read = ids;
            }
        }
        let bodies: Vec<(String, std::sync::Arc<Value>)> = pic
            .extra
            .iter()
            .filter(|(k, _)| k.starts_with("hoi4_states "))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !bodies.is_empty() {
            self.mem.states_bodies.extend(bodies);
            self.mem.states_day = Some(pic.hour);
        }
        if let Some(b) = pic.extra_of("hoi4_diplomacy_state").next() {
            self.mem.sides = Some(alloc::diplomacy_sides(b));
            self.mem.sides_day = Some(pic.hour);
        }
        if pic.extra_of("hoi4_weather").next().is_some() {
            self.mem.weather_day = Some(pic.hour);
        }
        if let Some(b) = pic.extra_of("hoi4_front_plan").next() {
            self.mem.front_plan = theatre::FrontPlanRead::from_body(b);
            self.mem.front_plan_for = b["enemies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().map(str::to_string))
                .collect();
        }
    }

    /// The group facts the guard and the lines decide on: a group released by a capitulation
    /// (its plan being deleted) is not a standing plan.
    /// Each own border state's side for the command structure and the layout: the land operations'
    /// targets are attacked; before any land operation, the plan's next dated war on land is (its armies
    /// form apart from the first hour); the borders of a war due and of the war's joiners are covers.
    fn structure_sides(
        &self,
        plan: &Value,
        w: &super::world::World,
        m: &super::front::FrontModel,
    ) -> BTreeMap<u32, alloc::Side> {
        let mut targets: BTreeSet<String> = self
            .mem
            .ops
            .iter()
            .filter(|o| o.owns() && o.kind == ops::Kind::Land)
            .flat_map(|o| o.enemies.iter().cloned())
            .collect();
        if targets.is_empty() {
            targets.extend(ops::next_dated_war(plan, w, m));
        }
        let cover: BTreeSet<String> = self
            .mem
            .war_due
            .iter()
            .chain(&self.joiners)
            .filter(|t| !targets.contains(*t))
            .cloned()
            .collect();
        alloc::state_sides_covering(m, &targets, &cover)
    }

    pub(crate) fn group_facts(&self, pic: &Picture) -> super::emit_guard::GroupFacts {
        let mut f = super::emit_guard::GroupFacts::of(pic, &self.mem.ledger);
        let released = super::capitulation::released_groups(&self.mem.cap);
        f.planned.retain(|g| !released.contains(g));
        f.mobile = self.mem.mobile_armies.clone();
        f.attacking = self.mem.attacking_armies.clone();
        f.attacking.extend(self.mem.split_attackers.iter().cloned());
        f.cut_off = self.mem.ledger.cut_off.clone();
        f.hold_cover = self
            .mem
            .alloc
            .iter()
            .flat_map(|a| a.task.iter())
            .filter(|(_, t)| matches!(t, alloc::Task::Hold(_)))
            .map(|(d, _)| d.clone())
            .collect();
        f
    }

    /// The mobile armies whose own attack is in (an offensive of their own holding divisions in
    /// the read): only then does the guard stop the group ordering their divisions; before it,
    /// the group's offensive stands (never nobody attacking).
    fn attacking_armies(&self, w: &super::world::World) -> BTreeSet<String> {
        self.mem
            .mobile_armies
            .iter()
            .filter(|a| {
                w.army_index.get(*a).is_some_and(|i| {
                    w.armies[*i]
                        .orders
                        .iter()
                        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
                        .any(|o| o.kind == "offensive" && o.divisions > 0)
                })
            })
            .cloned()
            .collect()
    }

    /// One game hour.
    /// The lane's one exit: every order the hour's rules made passes the group-plan guard
    /// ([`super::emit_guard`]) here and nowhere else.
    pub fn decide(&mut self, pic: &Picture, plan: &Value, outcomes: &[Outcome]) -> HourReport {
        let mut rep = self.decide_rules(pic, plan, outcomes);
        // THE PLAIN WAR PATH (the default): only the orders the war path marked go; every other
        // rule's order is a silenced row (what it wanted) and leaves no trace in the ledger
        if group_only(plan) {
            let keep = rep.war_path.clone();
            let (go, quiet): (Vec<Order>, Vec<Order>) = std::mem::take(&mut rep.orders)
                .into_iter()
                .partition(|o| keep.contains(&o.id));
            for o in quiet {
                self.mem.ledger.sent.retain(|_, s| s.order_id != o.id);
                let rule = rule_of(&o);
                let n = self.mem.silenced.entry(rule.clone()).or_default();
                n.0 += 1;
                // one row a rule a game day (it wants again every hour it is not answered)
                if n.1.is_none_or(|d| pic.hour - d >= DAY) {
                    n.1 = Some(pic.hour);
                    rep.records.push(json!({"kind": "silenced", "hour": pic.hour, "rule": rule, "wanted": n.0, "tool": o.tool, "args": o.args, "cause": o.cause,
                        "reason": "diagnostic_group_only: only the group's war path orders armies; this rule's orders are counted, not sent"}));
                }
            }
            rep.orders = go;
        }
        let mut facts = self.group_facts(pic);
        facts.pocket_claimed = self.mem.pocket_claimed.clone();
        let orders = std::mem::take(&mut rep.orders);
        rep.orders = super::emit_guard::guard(
            orders,
            &facts,
            &mut self.mem.ledger,
            pic.hour,
            &mut rep.records,
        );
        // every fault row of the hour (the guard's included) turned into an action with a deadline
        super::recover::run(
            &mut self.mem,
            pic.body("armies"),
            plan,
            pic.hour,
            rep.at_war,
            &mut rep.records,
        );
        // the pocket's own orders this hour (close, wall, reduce): one row when any go
        let pocket: Vec<Value> = rep
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_army_move" && [":close:", ":reduce:", ":wall"].iter().any(|k| o.cause.contains(k)))
            .map(|o| json!({"cause": o.cause, "army": o.args["army"], "province_id": o.args["province_id"], "divisions": o.args["divisions"].as_array().map_or(0, |a| a.len())}))
            .collect();
        if !pocket.is_empty() {
            rep.records.push(json!({"kind": "pocket_orders", "hour": pic.hour, "chosen": "move", "orders": pocket,
                "reason": "the divisions an operation claims for its pocket move (the group-plan guard passes exactly them)"}));
        }
        // THE ATTRIBUTION ROWS: at war, every rule's orders sent are counted by rule (its tool and
        // the head of its cause), whether the group's war path or another rule; once a game day a
        // row gives the day's counts with a cause of each, so a bed shows which rules acted after
        // the group's execute
        if rep.at_war {
            for o in &rep.orders {
                let e = self.mem.attribution.entry(rule_of(o)).or_default();
                e.0 += 1;
                if rep.war_path.contains(&o.id) {
                    e.1 += 1;
                }
                e.2.clone_from(&o.cause);
            }
            let since = *self.mem.attribution_day.get_or_insert(pic.hour);
            if pic.hour - since >= DAY {
                let rules: Vec<Value> = std::mem::take(&mut self.mem.attribution)
                    .into_iter()
                    .map(|(r, (n, path, cause))| json!({"rule": r, "orders": n, "war_path": path, "other": n - path, "cause": cause}))
                    .collect();
                rep.records.push(json!({"kind": "orders_by_rule", "hour": pic.hour, "since": since, "rules": rules,
                    "reason": "the orders this lane sent at war in the last game day by rule (war_path: the group's own and the stretch holder's)"}));
                self.mem.attribution_day = Some(pic.hour);
            }
        }
        rep
    }

    fn decide_rules(&mut self, pic: &Picture, plan: &Value, outcomes: &[Outcome]) -> HourReport {
        let t0 = Instant::now();
        let mut rep = HourReport::default();
        let hour = pic.hour;
        self.reads_made(pic);
        self.mem.ledger.absorb_at(outcomes, Some(hour));
        rep.records
            .extend(std::mem::take(&mut self.mem.ledger.retry_rows));
        super::mobile::absorb(&mut self.book, pic, plan);
        super::foe_side::absorb(&mut self.mem.foe, pic);
        let mut w = World::from_picture(pic, &self.book, plan);
        w.supply_axes.clone_from(&self.supply_axes);
        self.mem.foe.player.clone_from(&w.player);
        w.add_kept_graph(&self.mem.graph_rows);
        self.mem.div_at = w
            .divs
            .iter()
            .map(|d| {
                (
                    d.id.clone(),
                    (d.state, d.heading.and_then(|p| w.state_of_prov(p))),
                )
            })
            .collect();
        // the reserve's place (the last allocation's) decides whether the enemy's worst case counts
        w.reserve_state = self
            .mem
            .alloc
            .as_ref()
            .and_then(|a| a.reserve_at.as_deref())
            .and_then(|k| k.split(':').next())
            .and_then(|s| s.parse().ok());
        // what marches: the reserve's slowest division, whether all of it is fast, and whether
        // strategic redeployment is offered; the states read of today (or the last one)
        // (each read the picture lacks: the picture's own were read first and win)
        for (_, b) in self
            .mem
            .states_bodies
            .iter()
            .filter(|(k, _)| !pic.extra.contains_key(*k))
        {
            w.read_states(b);
        }
        {
            let reserve: Vec<&super::world::Div> = self
                .mem
                .alloc
                .as_ref()
                .map(|a| {
                    a.task
                        .iter()
                        .filter(|(_, t)| matches!(t, alloc::Task::Reserve(_)))
                        .filter_map(|(id, _)| w.div_index.get(id).map(|i| &w.divs[*i]))
                        .collect()
                })
                .unwrap_or_default();
            w.mover.fast = !reserve.is_empty() && reserve.iter().all(|d| d.fast);
            w.mover.kmh = reserve
                .iter()
                .filter_map(|d| self.book.facts(d.template.as_deref()).speed)
                .reduce(f64::min);
            w.mover.rail = offered("rail", &proven(pic, plan)).is_ok();
            if w.state_centre.is_empty() {
                w.unread.insert(
                    "march".into(),
                    format!("own state centres unread (hoi4_states): reserve march falls back to {} h per state", w.march.fallback_hours),
                );
            }
        }
        let owned = self
            .mem
            .ops
            .iter()
            .filter(|o| o.owns() && !o.axes.is_empty())
            .count();
        rep.records
            .extend(super::mobile::rows(&w, &mut self.book, plan, owned, None));
        let t_world = t0.elapsed().as_secs_f64() * 1e3;
        if w.unread.contains_key("armies") || w.unread.contains_key("wars") {
            rep.json = json!({"hour": hour, "skipped": w.unread});
            return rep;
        }
        let fp = FrontParams::from_plan(plan);
        // the odds' ground rules from the game's defines (a mod changes them); vanilla only
        // until a defines read answers, and a row says which is in use
        if !self.mem.ground_read {
            let body = pic.extra_of("hoi4_defines").next();
            if body.is_some() || !self.mem.ground_said {
                let (r, used) = GroundRules::from_read(body);
                rep.records.push(json!({"kind": "ground_rules", "hour": hour, "source": if body.is_some() { "defines" } else { "vanilla" }, "defines": used,
                    "reason": if body.is_some() { "the odds' ground rules from the game's defines as read (vanilla only where the read answered null)" }
                        else { "no defines read answered yet: the vanilla ground rules until one does" }}));
                self.rules = r;
                self.mem.ground_read = body.is_some();
                self.mem.ground_said = true;
                if body.is_none() && self.defines_requested(pic) {
                    self.mem.defines_asked = Some(hour);
                }
            }
        }
        // a foe division's value per enemy from this war's ended battles against it (each at its
        // own prediction when it began): a war going worse than predicted lowers our odds, better
        // raises them; the neutral prior until a battle ends
        self.mem.side_ended.retain(|t, _| w.enemies.contains(t));
        // the prior from both sides' divisions (foe_side.rs), neutral for a foe nobody answered
        let foes: BTreeSet<String> = w
            .enemies
            .iter()
            .chain(w.borders.iter().map(|b| &b.tag))
            .filter(|t| Some(*t) != w.player.as_ref())
            .cloned()
            .collect();
        w.side = super::foe_side::values(
            &self.mem.foe,
            w.player.as_deref(),
            &foes,
            &self.mem.side_ended,
        );
        w.own_line = {
            let mut n: BTreeMap<&str, usize> = BTreeMap::new();
            for t in w
                .divs
                .iter()
                .filter_map(|d| d.template.as_deref())
                .filter(|t| self.book.real.get(*t).is_some_and(|(_, v)| v.is_object()))
            {
                *n.entry(t).or_default() += 1;
            }
            n.into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
                .map(|(t, _)| t.to_string())
        };
        w.foe_facts = foes
            .iter()
            .filter_map(|t| {
                Some((
                    t.clone(),
                    super::foe_side::mix(&self.mem.foe.answers.get(t)?.1)?,
                ))
            })
            .collect();
        if self.mem.foe.row_hour.is_none_or(|h| hour - h >= DAY) && !w.side.is_empty() {
            self.mem.foe.row_hour = Some(hour);
            rep.records
                .extend(super::foe_side::rows(&self.mem.foe, &w.side));
        }
        let mut m = FrontModel::build(&w, &self.book, &fp, &self.rules);
        side_book(&mut self.mem, &w, &m);
        // guard intents: the segments facing those countries are held at their war need now
        if !self.guards.is_empty() {
            for s in m
                .segments
                .iter_mut()
                .filter(|s| self.guards.contains(&s.tag))
            {
                if s.relation == super::front::Relation::Peace {
                    s.relation = super::front::Relation::Hostile;
                }
                s.need = s.need.max(s.need_if_war);
                s.coverage = if s.own.len() >= s.need {
                    super::front::Coverage::Held
                } else if s.own.is_empty() {
                    super::front::Coverage::Empty
                } else {
                    super::front::Coverage::Thin
                };
            }
            let mut h = m.signature ^ 0x9e37_79b9_7f4a_7c15;
            for g in &self.guards {
                h = h.rotate_left(7) ^ control::fxhash(g);
            }
            m.signature = h;
        }
        let t_front = t0.elapsed().as_secs_f64() * 1e3;
        // operations: plan rows, then a computed one for an uncovered war front
        ops::from_plan(plan, &mut self.mem.ops, hour);
        // an operation whose every enemy capitulated ends (once) and is not re-created
        super::capitulation::end_operations(&mut self.mem.cap, &mut self.mem.ops, &w, hour);
        // a plan operation owns armies only once it is due: its prepare_from holds and its war
        // exists (not capitulated) or its dated declaration is within the planning lead (ops::wake)
        {
            let fig = self.mem.planning.clone().unwrap_or_default();
            let soon = ops::declarations_due(plan, hour, |_| ops::planning_lead(plan, &fig, 0).0);
            let planned = ops::declared_enemies(plan);
            for op in self.mem.ops.iter_mut() {
                let from = eval(&op.prepare_from, &w);
                if let Some(row) = ops::wake(op, &w, from, &soon, &planned, hour) {
                    rep.records.push(row);
                }
            }
        }
        if plan["units"]["propose_operations"].as_bool() != Some(false) {
            // the plan's dated declaration prepared ahead by the planning figure: the operation
            // and its group stand before the war; at war it is the war's operation
            if self.mem.planning.as_ref().is_none_or(|f| !f.read) {
                let body = pic.extra_of("hoi4_defines").next();
                if body.is_some() || self.mem.planning.is_none() {
                    let fig = ops::planning_figure(body);
                    rep.records.push(json!({"kind": "planning_figure", "hour": hour, "planning_max": fig.max, "planning_gain_a_day": fig.gain,
                        "defines": fig.used, "reason": if fig.read { "the game's planning defines as read (vanilla only where the read answered null)" }
                            else { "no defines read answered: the vanilla planning defines until one does" }}));
                    self.mem.planning = Some(fig);
                }
                if body.is_none() && self.defines_requested(pic) {
                    self.mem.defines_asked = Some(hour);
                }
            }
            let fig = self.mem.planning.clone().unwrap_or_default();
            type March = (GameHour, Option<(u32, usize, usize)>);
            let marches: BTreeMap<String, March> = ops::declared_enemies(plan)
                .into_iter()
                .map(|t| {
                    let x = ops::march_to_border(&w, &m, &t);
                    (t, x)
                })
                .collect();
            let lead_of =
                |t: &str| ops::planning_lead(plan, &fig, marches.get(t).map_or(0, |x| x.0));
            let due = ops::declarations_due(plan, hour, |t| lead_of(t).0);
            let lead_why = due.first().map(|t| {
                let (_, why) = lead_of(t);
                match marches.get(t).and_then(|x| x.1) {
                    Some((s, n, k)) => format!("{why}; {k} divisions missing on the border, the farthest needed: {n} in state {s}"),
                    None => why,
                }
            }).unwrap_or_default();
            for op in self
                .mem
                .ops
                .iter_mut()
                .filter(|o| o.ahead && o.enemies.iter().any(|e| w.enemies.contains(e)))
            {
                op.ahead = false;
                // its war began: the condition read in peace is stale until this hour's read (an
                // operation prepared ahead never drops its armies at the war's first hour)
                op.execute_held = false;
                rep.records.push(
                    json!({"kind": "operation", "operation": op.id, "hour": hour, "chosen": "war",
                    "reason": "the war prepared ahead began: the operation executes"}),
                );
            }
            let ratio = plan["units"]["war_displace_ratio"]
                .as_f64()
                .filter(|r| *r > 0.0)
                .unwrap_or(ops::DISPLACE_RATIO);
            let mut held_rows = Vec::new();
            let proposed = ops::propose_with(
                &w,
                &m,
                &self.mem.ops,
                hour,
                &ops::declared_enemies(plan),
                ratio,
                &mut held_rows,
            )
            .or_else(|| ops::propose_ahead(&w, &m, &self.mem.ops, hour, &due, &lead_why));
            // the held-war guard's rows: one a day per war and verdict
            for r in held_rows {
                if self.mem.stretch_rows.insert(format!(
                    "{}|war_{}|{}",
                    r["tag"].as_str().unwrap_or(""),
                    r["chosen"].as_str().unwrap_or(""),
                    hour.div_euclid(DAY)
                )) {
                    rep.records.push(r);
                }
            }
            // A SIDE OPERATION NEEDS AN ADVANTAGE THERE AND TAKES NOTHING FROM THE MAIN ONE (a live
            // bed: an offensive on a second enemy opened during the main operation and aborted at
            // odds 0.22): beside a running land operation, it starts only when the attack odds on
            // its own front, with the divisions already standing there, reach `units.side_min_odds`;
            // it is fought by the armies on its border only and its border is no focus of the
            // allocation (the main operation keeps every division the allocation gives it)
            let main = self
                .mem
                .ops
                .iter()
                .find(|o| o.owns() && o.kind == Kind::Land)
                .map(|o| o.id.clone());
            let proposed = match (proposed, main) {
                (Some(op), Some(main))
                    if op.displaces.is_none()
                        && op.id != main
                        && op.kind == Kind::Land
                        && !op.ahead
                        && op.enemies.iter().any(|e| w.enemies.contains(e)) =>
                {
                    let min = plan["units"]["side_min_odds"].as_f64().unwrap_or(0.6);
                    let odds = m
                        .segments
                        .iter()
                        .filter(|g| {
                            g.relation == super::front::Relation::War && op.enemies.contains(&g.tag)
                        })
                        .map(|g| g.attack.p)
                        .fold(0.0, f64::max);
                    let day = hour.div_euclid(DAY);
                    if odds < min {
                        if self
                            .mem
                            .stretch_rows
                            .insert(format!("{}|side_refused|{day}", op.id))
                        {
                            rep.records.push(json!({"kind": "operation", "operation": op.id, "hour": hour, "chosen": "side_refused", "main": main,
                                "value": odds, "assumptions": {"side_min_odds": min},
                                "reason": "a side operation beside the running one needs the attack odds there, with what already stands there, at side_min_odds: its border is held"}));
                        }
                        None
                    } else {
                        let mut op = op;
                        op.side = true;
                        rep.records.push(json!({"kind": "operation", "operation": op.id, "hour": hour, "chosen": "side", "main": main, "value": odds,
                            "assumptions": {"side_min_odds": min}, "reason": "the odds on its own front reach side_min_odds: fought by the armies on its border, no division drawn from the main operation"}));
                        Some(op)
                    }
                }
                (p, _) => p,
            };
            if let Some(mut op) = proposed {
                // the front plan's best route from each axis's front gives its objectives in order
                if let Some(routes) = self.mem.front_plan.routes.get(&op.enemies[0]) {
                    for axis in op.axes.iter_mut() {
                        let from = axis.from_states.clone();
                        let best = routes
                            .iter()
                            .filter(|(r, _)| {
                                r.first().is_some_and(|e| {
                                    from.iter()
                                        .any(|f| w.adj.get(f).is_some_and(|n| n.contains(e)))
                                })
                            })
                            .max_by(|a, b| a.1.total_cmp(&b.1));
                        if let Some((route, _)) = best {
                            axis.objectives = route.clone();
                        }
                    }
                    op.source = format!("{}; objectives: hoi4_front_plan routes", op.source);
                }
                // an operation ended by its own assessment (Done, kept for the record) never blocks
                // a war that still exists: the new one takes its place at once
                if let Some(i) = self.mem.ops.iter().position(|o| o.id == op.id && !o.owns()) {
                    rep.records.push(json!({"kind": "operation", "operation": op.id, "hour": hour, "chosen": "restart",
                        "reason": "the war still exists after the operation ended: fought again by a new one at once"}));
                    self.mem.ops.remove(i);
                }
                if let Some(d) = op.displaces.clone() {
                    if let Some(run) = self.mem.ops.iter_mut().find(|o| o.id == d && o.owns()) {
                        run.displace(hour, &op.id);
                        rep.records.push(json!({"kind": "operation", "operation": d, "hour": hour, "chosen": "displaced", "by": op.id,
                            "reason": "a held war whose cause changed is worth far more than this one: this war is held on its border meanwhile"}));
                    }
                }
                if !self.mem.ops.iter().any(|o| o.id == op.id) {
                    rep.records.push(json!({"kind": "operation", "operation": op.id, "hour": hour, "chosen": "start",
                        "reason": op.source, "value": {"axes": op.axes.len(), "armies": op.armies()}}));
                    self.mem.ops.push(op);
                }
            }
            // armies that came onto a fought border since join its computed operation
            for k in 0..self.mem.ops.len() {
                let taken: BTreeSet<String> = self
                    .mem
                    .ops
                    .iter()
                    .enumerate()
                    .filter(|(j, o)| *j != k && o.owns())
                    .flat_map(|(_, o)| o.armies())
                    .collect();
                let added = ops::enlist(&mut self.mem.ops[k], &w, &m, &taken);
                if !added.is_empty() {
                    rep.records.push(json!({"kind": "operation", "operation": self.mem.ops[k].id, "hour": hour, "chosen": "enlist",
                        "reason": "armies on the enemy's border not yet in an operation", "value": added}));
                }
            }
        }
        let pockets: Vec<ops::Pocket> = pic
            .extra_of("hoi4_encirclement_candidates")
            .flat_map(ops::pockets_of)
            .collect();
        let tp = TheatreParams::default();
        let caps = proven(pic, plan);
        let inv = pic.extra_of("hoi4_invasion_gates").next();
        let stats = pic.extra_of("hoi4_war_stats").next();
        let me = w.player.clone().unwrap_or_default();
        let ap_assess = super::assess::AssessParams::default();
        self.mem.directives.hour(
            plan,
            &w,
            &m,
            &mut self.mem.ops,
            pic,
            hour,
            fp.attack_confidence,
            &mut rep.records,
        );
        // the odds an operation leaves Prepare on: the allocation's attack line, the rules the
        // front was read with, the planning figure in use; its latest date the plan's
        // `units.prepare_max_days`, else the whole planning lead (cap over the daily gain)
        let (prep_cap, prep_gain) = {
            let fig = self.mem.planning.clone().unwrap_or_default();
            (
                plan["units"]["planning_cap"]
                    .as_f64()
                    .filter(|c| *c > 0.0)
                    .unwrap_or(fig.max),
                fig.gain,
            )
        };
        let prep_max_days = plan["units"]["prepare_max_days"]
            .as_i64()
            .filter(|d| *d >= 0)
            .unwrap_or_else(|| ops::lead_days(prep_cap, prep_gain));
        for op in self.mem.ops.iter_mut() {
            op.params.attack_line = fp.attack_confidence;
            op.params.rules = self.rules.clone();
            op.params.planning_cap = prep_cap;
            op.params.planning_gain = prep_gain;
            op.params.prepare_max_days = prep_max_days;
            let present = op
                .armies()
                .iter()
                .filter(|a| w.army_index.contains_key(*a))
                .count();
            op.params.settled =
                op.kind != Kind::Land || present < 2 || self.mem.settled_ops.contains(&op.id);
            if op.kind == Kind::Sea && op.owns() && !self.mem.sea.contains_key(&op.id) {
                let row = plan["operations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|r| r["id"].as_str() == Some(op.id.as_str()));
                self.mem
                    .sea
                    .insert(op.id.clone(), row.map(SeaOp::from_row).unwrap_or_default());
            }
            if op.method == "pockets" {
                if let Err(missing) = offered("pockets", &caps) {
                    op.method = "broad";
                    rep.records.push(json!({"kind": "method_not_offered", "operation": op.id, "hour": hour,
                        "chosen": "broad", "rejected": [{"option": "pockets", "why": "capabilities not proven", "missing": missing}],
                        "reason": "a method is offered only when what it needs is proven"}));
                }
            }
            let mut go = go_of(&op.go, &w, plan, &op.id);
            if go == Some(false) {
                rep.records.extend(op.override_dead_condition(&w, hour));
            }
            // the plan's own condition, before readiness waits: an operation waiting for it owns nothing
            if let Some(row) = op.note_execute(go, hour) {
                rep.records.push(row);
            }
            // every wait below names its rule, why and what ends it (directives::Steer::speak_wait)
            let raw_go = go;
            let mut wait: Option<(String, String, String)> = None;
            if op.phase == Phase::Prepare && op.due && !op.execute_latched {
                match raw_go {
                    Some(false) => wait = Some(("execute_on".into(), format!("the plan's execute condition {} does not hold", op.go), format!("{} holds", op.go))),
                    None => wait = Some(("execute_on UNKNOWN".into(), format!("the plan's execute condition {} could not be decided: UNKNOWN counts against the start", op.go), format!("{} is read and holds", op.go))),
                    Some(true) => {}
                }
            }
            if op.phase == Phase::Prepare {
                if let Some((rule, ends)) = self.mem.directives.wait_of(&op.id) {
                    go = Some(false);
                    wait = Some((rule.clone(), format!("held in Prepare by {rule}"), ends));
                }
            }
            if op.phase == Phase::Prepare && go == Some(true) {
                if let Err(why) = theatre::ground_ready(op, &m, &tp) {
                    op.log.push((hour, format!("waits: {why}")));
                    go = Some(false);
                    wait = Some((
                        "ground".into(),
                        why,
                        "the ground read clears (theatre::ground_ready)".into(),
                    ));
                }
            }
            if op.kind == Kind::Sea && op.phase == Phase::Prepare && go == Some(true) {
                // a sea operation goes when its wave is drawn and the gates are open
                let ready = self
                    .mem
                    .sea
                    .get(&op.id)
                    .is_some_and(|s| s.ready(&w, inv, &tp));
                if !ready {
                    go = Some(false);
                    wait = Some((
                        "sea".into(),
                        "its wave is not drawn or the invasion gates are closed".into(),
                        "the wave is drawn and the gates open".into(),
                    ));
                }
            }
            rep.records
                .extend(self.mem.directives.speak_wait(op, wait, raw_go, hour));
            op.params.apply_pockets(&plan["units"]["pockets"]);
            op.mobile_armies = self.mem.mobile_armies.clone();
            ops::step(op, &w, &m, go, &pockets, hour);
            if stats.is_some() {
                let reads = super::assess::enemy_reads(pic.body("wars"), stats, &me, &op.enemies);
                op.assess(&w, &reads, &ap_assess);
            }
            rep.records.append(&mut op.records);
        }
        // a done operation is kept 30 days for the record, then dropped
        self.mem
            .ops
            .retain(|o| o.phase != Phase::Done || hour - o.phase_since < 30 * DAY);
        let (march, march_rows) = ops::border_march(&mut self.mem.ops, &w, &m, hour);
        rep.records.extend(march_rows);
        let mut out = ops::outputs(&self.mem.ops, &w, &m);
        for (d, x) in march {
            out.intents.entry(d).or_insert(x);
        }
        rep.records.append(&mut out.records);
        let claimed: BTreeSet<String> = out
            .intents
            .iter()
            .filter(|(_, (it, _))| {
                matches!(
                    it,
                    control::Intent::Close { .. }
                        | control::Intent::Wall { .. }
                        | control::Intent::Exploit { .. }
                )
            })
            .map(|(d, _)| d.clone())
            .collect();
        // a division whose pocket task ended this hour goes back to its front this hour
        control::note_pocket_released(&mut self.mem.ledger, &claimed, hour);
        self.mem.pocket_claimed = claimed;
        // THE DISCONNECTED STRETCH (before the group forms): each running land operation's border
        // stretch with no land link through our territory to the rest is held by one army outside
        // any group, kept apart from the structure (never grouped), out of the group's front
        let mut stretches: Vec<super::stretch::Stretch> = Vec::new();
        // every stretch's states by operation, held or not (a stretch without a holder is no less
        // apart from the group's front)
        let mut apart: Vec<(String, BTreeSet<super::world::StateId>)> = Vec::new();
        let running: BTreeSet<String> = self
            .mem
            .ops
            .iter()
            .filter(|o| o.owns() && o.kind == Kind::Land)
            .map(|o| o.id.clone())
            .collect();
        self.mem
            .stretch_holders
            .retain(|(o, _, _)| running.contains(o));
        self.mem
            .stretch_forming
            .retain(|(o, _, _, _)| running.contains(o));
        // the holders' formation orders (they go with the sizing's)
        let mut form_orders: Vec<Order> = Vec::new();
        // division -> the stretch holder a gathering detach moves it into this pass
        let mut gathered: BTreeMap<String, String> = BTreeMap::new();
        let mut split_all: Vec<super::stretch::Stretch> = Vec::new();
        let hostile_now = super::lines::hostile_border(&m);
        for op in self
            .mem
            .ops
            .iter()
            .filter(|o| o.owns() && o.kind == Kind::Land)
        {
            match super::stretch::split(
                &w,
                &m,
                &self.mem.graph,
                &self.mem.own_read,
                &op.id,
                &op.enemies,
                &self.mem.stretch_holders,
            ) {
                Ok(mut v) => {
                    // EVERY STRETCH HAS A HOLDER FROM THE FIRST READ ON ([`super::stretch::formation`]):
                    // one without forms it now from what stands there or nearest; still none is a
                    // fault of the same hour naming what is missing
                    let held_elsewhere: BTreeSet<String> = self
                        .mem
                        .stretch_holders
                        .iter()
                        .filter(|(o, _, _)| o != &op.id)
                        .map(|(_, _, a)| a.clone())
                        .collect();
                    for st in v.iter_mut().filter(|s| s.army.is_none()) {
                        let free = |a: &super::world::Army| {
                            !out.task_armies.contains(&a.name)
                                && !held_elsewhere.contains(&a.name)
                                && a.states.keys().all(|s| !hostile_now.contains(s))
                        };
                        // A CUT-OFF PART IS HELD FROM THE HOUR IT IS CUT OFF (a war bed: the
                        // exclave's divisions stood in a group whose plan stood; its front spread
                        // them over the main border in 9 days and the part was lost in 4 of 4
                        // wars): what stands there is detached into its own army out of any
                        // group, the planned one's included (the guard passes such a detach)
                        let may_detach = |_: &super::world::Army| true;
                        let missing = match super::stretch::formation(
                            &w,
                            st,
                            &self.mem.stretch_forming,
                            may_detach,
                            free,
                        ) {
                            Err(why) => why,
                            Ok(f) => {
                                let mut sent: Vec<String> = Vec::new();
                                for step in f {
                                    let (tool, args, key, divs, from) = match &step {
                                        super::stretch::Formation::Formed(a)
                                        | super::stretch::Formation::Free { army: a, .. } => {
                                            st.kept = matches!(
                                                step,
                                                super::stretch::Formation::Formed(_)
                                            );
                                            st.why = format!(
                                                "{}; its holder: {a} ({})",
                                                st.why,
                                                if st.kept {
                                                    "formed for it"
                                                } else {
                                                    "outside any group with no task, nearest by march"
                                                }
                                            );
                                            st.army = Some(a.clone());
                                            break;
                                        }
                                        super::stretch::Formation::Create { state, divisions } => (
                                            "hoi4_army_create",
                                            json!({"state_id": state}),
                                            format!("state:{state}|stretch_holder"),
                                            divisions.clone(),
                                            None,
                                        ),
                                        super::stretch::Formation::Detach { from, divisions }
                                        | super::stretch::Formation::Gather {
                                            from,
                                            divisions,
                                            ..
                                        } => (
                                            "hoi4_army_detach",
                                            json!({"army": from, "divisions": divisions}),
                                            format!("army:{from}|stretch_holder"),
                                            divisions.clone(),
                                            Some(from.clone()),
                                        ),
                                    };
                                    let cause = format!(
                                        "{}:stretch_holder:{:?}:{}",
                                        op.id,
                                        st.states,
                                        divs.join(",")
                                    );
                                    // (re-sent only on a changed cause or a game day without the army read)
                                    if self.mem.ledger.may_send(&key, &cause, hour, DAY) {
                                        let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                                        self.mem.ledger.sent.insert(
                                            key,
                                            control::Sent {
                                                hour,
                                                cause: cause.clone(),
                                                state: control::SentState::Pending,
                                                order_id: id.clone(),
                                            },
                                        );
                                        if let super::stretch::Formation::Create { state, .. } =
                                            &step
                                        {
                                            self.mem.creates.push((hour, *state));
                                        }
                                        if let Some(f) = &from {
                                            out.busy.insert(f.clone());
                                        }
                                        rep.records.push(json!({"kind": "stretch_holder_forming", "operation": op.id, "hour": hour, "states": st.states, "tool": tool, "args": args,
                                            "divisions": divs.len(), "need": st.need, "step": format!("{step:?}").split([' ', '{', '(']).next().unwrap_or(""),
                                            "reason": "the stretch has no holder: an army of its own is formed of the divisions standing there, else the nearest outside any group"}));
                                        form_orders.push(Order {
                                            id,
                                            lane: control::LANE,
                                            tool: tool.into(),
                                            args,
                                            objects: vec![key_object(&from, &step)],
                                            cause,
                                            value: 5.0,
                                            expect: None,
                                            undoes: vec![],
                                        });
                                        // (one rule a division a pass: the formation's detach is
                                        // the one order for its divisions; the cover's own detach
                                        // of the same division waits for the next picture)
                                        gathered.extend(divs.iter().map(|d| {
                                            (
                                                d.clone(),
                                                format!("the holder formed for {:?}", st.states),
                                            )
                                        }));
                                    }
                                    self.mem.stretch_forming.retain(|(o, s, d, _)| {
                                        !(o == &op.id && s == &st.states && d == &divs)
                                    });
                                    self.mem.stretch_forming.push((
                                        op.id.clone(),
                                        st.states.clone(),
                                        divs,
                                        hour,
                                    ));
                                    sent.push(tool.to_string());
                                }
                                format!("its holder is being formed ({})", sent.join(", "))
                            }
                        };
                        if st.army.is_none()
                            && self
                                .mem
                                .stretch_rows
                                .insert(format!("{}|no_holder|{:?}|{hour}", op.id, st.states))
                        {
                            rep.records.push(json!({"kind": "fault", "fault": "stretch_without_holder", "code": "stretch_without_holder", "operation": op.id, "hour": hour,
                                "states": st.states, "need": st.need, "missing": missing,
                                "reason": "a stretch split off the main border has no holding army this hour: nothing is sized or sent to it until one stands"}));
                        }
                    }
                    // WHAT STANDS ON A CUT-OFF PART JOINS ITS HOLDER (the safety net when a group
                    // already holds them: its front would spread them over the main border): the
                    // divisions of a group's army standing on the stretch, not in battle, are
                    // detached into the holder (outside any group; the donor keeps one)
                    for st in v.iter() {
                        let Some(h) = st.army.as_ref().filter(|h| {
                            w.army_index
                                .get(*h)
                                .is_some_and(|i| w.armies[*i].group.is_none())
                        }) else {
                            continue;
                        };
                        for a in w
                            .armies
                            .iter()
                            .filter(|a| a.group.is_some() && &a.name != h)
                        {
                            let mut ids: Vec<String> = a
                                .divs
                                .iter()
                                .filter(|i| {
                                    w.divs[**i].state.is_some_and(|s| st.states.contains(&s))
                                        && !w.divs[**i].in_combat
                                })
                                .map(|i| w.divs[*i].id.clone())
                                .collect();
                            ids.sort();
                            ids.truncate(a.divs.len().saturating_sub(1));
                            if ids.is_empty() {
                                continue;
                            }
                            let key = format!("army:{}|stretch_gather", a.name);
                            let cause = format!(
                                "{}:stretch_holder:{:?}:{}",
                                op.id,
                                st.states,
                                ids.join(",")
                            );
                            if !self.mem.ledger.may_send(&key, &cause, hour, DAY) {
                                continue;
                            }
                            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                            self.mem.ledger.sent.insert(
                                key.clone(),
                                control::Sent {
                                    hour,
                                    cause: cause.clone(),
                                    state: control::SentState::Pending,
                                    order_id: id.clone(),
                                },
                            );
                            out.busy.insert(a.name.clone());
                            gathered.extend(ids.iter().map(|d| (d.clone(), h.clone())));
                            let args = json!({"army": a.name, "divisions": ids, "into": h});
                            rep.records.push(json!({"kind": "stretch_holder_gathering", "operation": op.id, "hour": hour, "states": st.states, "holder": h, "from": a.name,
                                "group": a.group, "divisions": ids.len(), "need": st.need,
                                "reason": "divisions of a group's army stand on a part cut off from the rest: they join its holder, out of the group whose front would spread them away"}));
                            form_orders.push(Order {
                                id,
                                lane: control::LANE,
                                tool: "hoi4_army_detach".into(),
                                args,
                                objects: vec![format!("army:{}", a.name)],
                                cause,
                                value: 5.0,
                                expect: None,
                                undoes: vec![],
                            });
                        }
                    }
                    // the holders kept are this read's (a stretch reconnected or lost drops its own)
                    self.mem.stretch_holders.retain(|(o, _, _)| o != &op.id);
                    self.mem.stretch_forming.retain(|(o, s, _, _)| {
                        o != &op.id || v.iter().any(|x| x.army.is_none() && x.states == *s)
                    });
                    for st in &v {
                        if let Some(a) = &st.army {
                            self.mem.stretch_holders.push((
                                op.id.clone(),
                                st.states.clone(),
                                a.clone(),
                            ));
                        }
                    }
                    for st in v {
                        apart.push((op.id.clone(), st.states.clone()));
                        split_all.push(st.clone());
                        let key = format!("{}|{:?}|{:?}", op.id, st.states, st.army);
                        if self.mem.stretch_rows.insert(key) {
                            let on =
                                st.army
                                    .as_ref()
                                    .and_then(|a| w.army_index.get(a))
                                    .map_or(0, |i| {
                                        w.armies[*i]
                                            .states
                                            .iter()
                                            .filter(|(s, _)| st.states.contains(s))
                                            .map(|(_, n)| *n)
                                            .sum::<u32>()
                                    });
                            rep.records.push(super::stretch::row(&st, hour, on));
                        }
                        if let Some(a) = &st.army {
                            // a kept holder another hand put in a group belongs to that group's
                            // plan: no order of ours names it there (a fault a game day)
                            if let Some(g) =
                                w.army_index.get(a).and_then(|i| w.armies[*i].group.clone())
                            {
                                if self.mem.stretch_rows.insert(format!(
                                    "{}|grouped|{a}|{}",
                                    op.id,
                                    hour.div_euclid(DAY)
                                )) {
                                    rep.records.push(json!({"kind": "fault", "fault": "stretch_holder_grouped", "code": "stretch_holder_grouped", "operation": op.id,
                                        "hour": hour, "army": a, "group": g, "states": st.states,
                                        "reason": "the stretch's kept holder stands in a group: the group's front spreads it over its whole length; no order of this lane moves it out"}));
                                }
                                continue;
                            }
                            out.task_armies.insert(a.clone());
                            stretches.push(st);
                        }
                    }
                }
                Err(why) => {
                    if self.mem.stretch_rows.insert(format!(
                        "{}|unjudged|{}",
                        op.id,
                        hour.div_euclid(DAY)
                    )) {
                        rep.records.push(json!({"kind": "stretch_unjudged", "operation": op.id, "hour": hour, "reason": why}));
                    }
                }
            }
        }
        let holders: BTreeSet<String> = stretches.iter().filter_map(|s| s.army.clone()).collect();
        self.mem.ledger.cut_off = w
            .divs
            .iter()
            .filter(|d| {
                d.state
                    .is_some_and(|s| apart.iter().any(|(_, st)| st.contains(&s)))
            })
            .map(|d| d.id.clone())
            .collect();
        for op in self.mem.ops.iter().filter(|o| o.owns()) {
            for (a, wish) in theatre::axis_wishes(op, &m, &w, &tp) {
                let supply = wish
                    .1
                    .split(":supply ")
                    .nth(1)
                    .and_then(|x| x.split(' ').next())
                    .and_then(|x| x.parse::<f64>().ok());
                let Some(sup) = supply.filter(|_| !wish.0) else {
                    if !wish.0 {
                        out.armies_want.insert(a, wish);
                    } else {
                        self.mem.supply_stops.remove(&a);
                    }
                    continue;
                };
                // a stop for supply is worth it only while standing refills (a live bed stopped
                // all six armies at 0.16 and they stood a month at the same supply: the
                // railhead, not the halt, sets it). Judged after a game day standing: risen by
                // the resume band, it stands on; else the attack goes on, and stops again only
                // below what standing could not raise by the band
                // an action the supply lane ordered acts inside the operation (its day row says
                // so): the formation keeps fighting while it takes effect, the stop does not hold
                if let Some(ans) = self.supply_answered.get(&a) {
                    if self.mem.stretch_rows.insert(format!(
                        "{}|supply_answered|{a}|{}",
                        op.id,
                        hour.div_euclid(DAY)
                    )) {
                        rep.records.push(json!({"kind": "supply_stop_answered", "army": a, "operation": op.id, "hour": hour, "supply_now": sup,
                            "inputs": {"supply_lane": ans}, "reason": "a corrective supply action is ordered and acts inside the operation: the attack goes on"}));
                    }
                    self.mem.supply_stops.remove(&a);
                    continue;
                }
                let e = self
                    .mem
                    .supply_stops
                    .entry(a.clone())
                    .or_insert((hour, sup, None));
                if let Some(futile) = e.2 {
                    if sup + tp.supply_band > futile {
                        continue;
                    }
                    *e = (hour, sup, None);
                }
                if hour - e.0 >= DAY && sup < e.1 + tp.supply_band {
                    rep.records.push(json!({"kind": "supply_stop_futile", "army": a, "operation": op.id, "hour": hour,
                        "supply_at_stop": e.1, "supply_now": sup, "hours_stood": hour - e.0,
                        "reason": "standing did not refill the supply: the attack goes on"}));
                    e.2 = Some(sup);
                    continue;
                }
                out.armies_want.insert(a, wish);
            }
        }
        let t_ops = t0.elapsed().as_secs_f64() * 1e3;
        // allocation: re-run on a material change, a changed claim set, new divisions or a day
        let mut ap = AllocParams::from_plan(plan);
        // what each attacked stretch's supply carries and the fuel the attack weighs (the hour's
        // reads; unread is None and named in the stretch's supply_bound row)
        ap.supply = pic
            .extra_body(
                super::theatre::SUPPLY_READ,
                &super::theatre::supply_read_args(),
            )
            .and_then(super::theatre::SupplyPicture::of);
        ap.resources = pic.extra_body("hoi4_resources", &json!({})).cloned();
        // the operation's enemies (preparing or running): their borders get what the objective needs
        ap.focus = ops::alloc_focus(&self.mem.ops, &w);
        if let Some((friendly, goals)) = &self.mem.sides {
            ap.friendly = friendly.clone();
            ap.planned_war = goals.clone();
        }
        ap.planned_war.extend(ops::declared_enemies(plan));
        ap.planned_war.extend(
            self.mem
                .ops
                .iter()
                .filter(|o| o.owns() || o.waits_to_execute())
                .flat_map(|o| o.enemies.iter().cloned()),
        );
        // A BORDER OF A WAR DUE IS SCREENED AT ITS WAR NEED BEFORE THE DECLARATION (campaign game 6:
        // the Dutch screens kept 3 of their 7-12 and the declaration found the border empty)
        {
            let fig = self.mem.planning.clone().unwrap_or_default();
            // THE LEAD COVERS THE JOINERS' BORDERS (a war bed: the joiner's border stood at 0 of its
            // war need on the declaration day): the next dated war's lead is the longest march to
            // its own border or to a joiner's the declaration check reads ahead
            // (`intent:joins:<TAG>`), plus the planning time and the allocation's own settle (one
            // re-run period, a game day); the lead goes to the declaration check
            // (`units:lead:<TAG>`), which reads the joiners from its start
            let next_war = ops::next_dated_war(plan, &w, &m);
            let lead_of = |t: &str| {
                let mut march = ops::march_to_border(&w, &m, t).0;
                if next_war.as_deref() == Some(t) {
                    for j in self
                        .joiners
                        .iter()
                        .filter(|j| !w.enemies.contains(*j) && !ap.friendly.contains(*j))
                    {
                        march = march.max(ops::march_to_border(&w, &m, j).0);
                    }
                }
                ops::planning_lead(plan, &fig, march).0 + ALLOC_SETTLE
            };
            if let Some(t) = &next_war {
                rep.writes.push((
                    format!("units:lead:{t}"),
                    json!({"hour": hour, "lead_hours": lead_of(t), "joiners": self.joiners}),
                ));
            }
            let due = ops::declarations_due(plan, hour, lead_of);
            let declared = ops::declared_enemies(plan);
            self.mem.war_due.extend(due);
            self.mem.war_due.retain(|t| {
                declared.contains(t) && !w.enemies.contains(t) && !w.capitulated.contains(t)
            });
            ap.war_due = self.mem.war_due.clone();
            // the shapes' wait reaches the game's planning cap at its gain a day (the defines as
            // read, mod-aware), unless the plan names them
            let sh = &plan["units"]["shapes"];
            if sh["planning_ready"].as_f64().is_none() {
                ap.shapes.planning_ready = fig.max;
            }
            if sh["planning_per_day"].as_f64().is_none() {
                ap.shapes.planning_per_day = fig.gain.max(1e-6);
            }
            // EVERY BORDER THE WAR OPENS (a war bed: France, which joins the Polish war, was
            // screened as a neutral at a quarter of its threat while the Polish preparation took
            // the divisions standing on its border; on the declaration day 1-2 stood of the 9 held
            // there): the joiners the declaration check reads (`intent:joins:<TAG>`) are due with
            // the war, their borders held at the war need before the declaration
            if !ap.war_due.is_empty() {
                ap.war_due.extend(
                    self.joiners
                        .iter()
                        .filter(|t| {
                            !w.enemies.contains(*t)
                                && !w.capitulated.contains(*t)
                                && !ap.friendly.contains(*t)
                        })
                        .cloned(),
                );
            }
        }
        // the divisions a cut-off stretch keeps hold only inside it (the defence reads the same map)
        ap.stretch = stretch_map(&w, &apart, &stretches);
        self.mem.directives.alloc(&mut ap);
        self.mem.front_home = alloc::front_tasks(&w, &self.mem.front_home);
        ap.front = self.mem.front_home.clone();
        // the cover groups claim only their borders' hold need (the rest is the attack's)
        ap.cover_groups = Cover::of(
            &w,
            self.structure_sides(plan, &w, &m),
            self.mem
                .war_due
                .iter()
                .chain(self.joiners.iter().filter(|_| !self.mem.war_due.is_empty()))
                .cloned()
                .collect(),
        )
        .groups;
        let rerun = match &self.mem.alloc {
            None => true,
            Some(a) => {
                a.front_signature != m.signature
                    || w.divs.len() != self.mem.last_divs
                    || hour - a.made_at >= DAY
                    || a.focus != ap.focus
                    || a.war_due_tags != ap.war_due
                    || a.task
                        .values()
                        .filter(|t| matches!(t, Task::Op(..)))
                        .count()
                        + a.claims_released
                        != out.claims.len()
                    || a.front_in != ap.front
                    || a.cover_groups != ap.cover_groups
            }
        };
        if rerun {
            let a = alloc::allocate(
                &w,
                &m,
                &fp,
                &self.rules,
                &ap,
                &out.claims,
                self.mem.alloc.as_ref(),
                hour,
            );
            rep.records.push(json!({"kind": "allocation", "hour": hour, "chosen": a.objective,
                "value": a.hold_shortfall, "reason": "re-run: front changed materially, new divisions, claims changed or a day passed",
                "moved": a.moved, "free": a.free, "pool_shares": a.pool_shares, "front": a.front.len(), "covered": a.covered, "tasks": a.json()["tasks"], "attack_ratio": a.attack_ratio, "screens": a.screens, "stretches": a.stretches, "focus": ap.focus,
"war_due": a.war_due, "war_due_tags": ap.war_due, "war_due_kept": a.war_due_kept.len(), "cover_claim": a.cover_claim.iter().map(|(g, (c, n, k, f))| json!({"group": g, "claimed": c, "need": n.map_or(json!("UNKNOWN"), |n| json!(n)), "kept": k, "freed": f})).collect::<Vec<_>>(),
                "side": w.enemies.iter().map(|t| { let s = w.side.get(t).copied().unwrap_or_else(super::odds::side_prior);
                    (t.clone(), json!({"value": (s.value * 1000.0).round() / 1000.0, "battles": s.battles, "basis": if s.battles > 0 { "this war's ended battles against it at their own predictions, prior 1.0 at weight 1" } else { "neutral prior: no battle against it has ended" },
                        "band": [(s.band.0 * 1000.0).round() / 1000.0, (s.band.1 * 1000.0).round() / 1000.0]})) }).collect::<serde_json::Map<String, Value>>(),
                "assumptions": {"hold_confidence": fp.hold_confidence, "quota_hysteresis": ap.quota_hysteresis,
                "threat_from_enemy_reader": !w.threat.is_empty(), "caps": caps.as_ref().map(|c| c.len())}}));
            for f in a.faults.iter().chain(&a.decisions) {
                let mut f = f.clone();
                f["hour"] = json!(hour);
                rep.records.push(f);
            }
            for r in &a.raised {
                rep.records.push(json!({"kind": "screen_raised", "hour": hour, "border": r["key"], "tag": r["tag"], "keeps": r["keeps"], "was": r["was"],
                    "enemy": r["enemy"], "reason": "the threat on a screened border grew: it pulls back what it needs from the operation"}));
            }
            self.mem.alloc = Some(a);
            self.mem.last_divs = w.divs.len();
        }
        let a = self.mem.alloc.clone().unwrap_or_default();
        let t_alloc = t0.elapsed().as_secs_f64() * 1e3;
        // port guards from the reserve (below the operations' intents)
        let mut arb = control::Arbiter::default();
        if plan["units"]["guard_ports"].as_bool() != Some(false) {
            let reserve: Vec<String> = a
                .task
                .iter()
                .filter(|(_, t)| matches!(t, Task::Reserve(_)))
                .map(|(d, _)| d.clone())
                .collect();
            arb.offer(
                theatre::port_guards(&w, &m, &reserve, plan),
                "port_guard",
                &a,
                hour,
            );
        }
        // THE DEFENCE ANSWERS (below the operations' intents): undefended and lost own states
        // a fallback line whose army's group plan stands would be refused at the emit (the army
        // is the group's): the defence mans its states with divisions it claims instead
        let mut fallback_by_defence: BTreeSet<String> = BTreeSet::new();
        let mut fold_now: BTreeSet<super::world::StateId> = BTreeSet::new();
        if plan["units"]["defend"]["enabled"].as_bool() != Some(false) {
            let running = self
                .mem
                .ops
                .iter()
                .any(|o| o.owns() && o.kind == Kind::Land && o.phase >= Phase::Breakthrough);
            let mut lines: Vec<Vec<super::world::StateId>> = Vec::new();
            if offered("fallback", &caps).is_ok() {
                let facts0 = self.group_facts(pic);
                for (army, states, _) in theatre::fallback_lines(
                    &w,
                    &m,
                    &self.mem.front_plan,
                    fp.hold_confidence,
                    &a.front,
                ) {
                    if super::emit_guard::blocked(
                        "hoi4_army_fallback",
                        &json!({"army": army}),
                        &facts0,
                    )
                    .is_some()
                    {
                        lines.push(states);
                        fallback_by_defence.insert(army);
                    }
                }
            }
            // the countries a declaration is due against: the land operations' enemies and the
            // targets of the plan's next dated declaration (their border states' holds are delivered)
            let next_at = declare_rows(plan)
                .filter(|(_, at)| *at >= hour)
                .map(|(_, at)| at)
                .min();
            let mut due: BTreeSet<String> = self
                .mem
                .ops
                .iter()
                .filter(|o| o.owns() && o.kind == Kind::Land)
                .flat_map(|o| o.enemies.iter().cloned())
                .collect();
            due.extend(
                declare_rows(plan)
                    .filter(|(_, at)| Some(*at) == next_at)
                    .map(|(t, _)| t),
            );
            // AN ORDER NOT APPLIED IS ANSWERED BY ANOTHER ROUTE: the divisions whose defence
            // order the game answered without effect in the last game day, or that control could
            // not order, are not named again; others go
            let mut dp = super::defend::DefendParams::from_plan(plan);
            self.mem.defend_held.retain(|_, h| hour - *h < DAY);
            dp.failed = self.mem.ledger.failed_since("defend:", hour - DAY);
            dp.failed.extend(self.mem.defend_held.keys().cloned());
            // the divisions a cut-off stretch keeps answer only inside it (the guard below drops the rest)
            dp.stretch = stretch_map(&w, &apart, &stretches);
            let ans = super::defend::answer_with(
                &w,
                &m,
                &a,
                &out.claims,
                running,
                &dp,
                &mut self.mem.defend_seen,
                hour,
                &lines,
                &due,
            );
            self.mem.pocket_claimed.extend(ans.intents.keys().cloned());
            fold_now.extend(ans.fold_now.iter().copied());
            arb.offer(ans.intents, "defence", &a, hour);
            for r in ans.records {
                // one row an answer a game day (the ledger keeps the orders from repeating)
                if self.mem.stretch_rows.insert(format!(
                    "defend|{}|{}|{}|{}",
                    r["event"],
                    r["state"],
                    r["chosen"],
                    hour.div_euclid(DAY)
                )) {
                    rep.records.push(r);
                }
            }
        }
        arb.offer(out.intents.clone(), "operation", &a, hour);
        // DIRECT DIVISION ORDERS BESIDE THE PLANS (owner on stream: "why are we not microing?"): at
        // war, once a game day, gaps driven through, closed pockets reduced, divisions about to be
        // cut off or breaking pulled back and relieved, holes plugged; only divisions no source
        // above took this hour, under every plan order's value. Their moves pass the group-plan
        // guard by division id like a pocket's own (they move no army's plan)
        {
            let mut mp = ControlParams::from_plan(plan);
            // the main effort's fast divisions the mobile reserve is drawn from
            mp.mobile = self
                .mem
                .mobile_armies
                .iter()
                .filter_map(|a| {
                    w.army_index
                        .get(a)
                        .and_then(|i| w.armies[*i].group.clone())
                        .map(|g| (g, a.clone()))
                })
                .collect();
            let md = super::micro::decide(&w, &a, &arb.intents, &mp, &mut self.mem.micro, hour);
            self.mem.pocket_claimed.extend(md.intents.keys().cloned());
            self.mem
                .pocket_claimed
                .extend(self.mem.micro.reserve.iter().cloned());
            arb.offer(md.intents, "micro", &a, hour);
            rep.records.extend(md.rows);
        }
        for r in std::mem::take(&mut arb.rows) {
            if self.mem.stretch_rows.insert(format!(
                "arb|{}|{}|{}|{}",
                r["division"],
                r["chosen"],
                r["lost"],
                hour.div_euclid(DAY)
            )) {
                rep.records.push(r);
            }
        }
        let mut intents: OpIntents = arb.intents;
        // A STRETCH KEEPS WHAT STANDS ON IT: no task of the allocation, the defence or an
        // operation takes a division of its holder or one standing on its states away (59 war
        // beds: the allocation kept a cut-off border's divisions in 149 of 29,038 rows; the
        // stretch is held by its holder's own front, fed by the sizing's transfers)
        let kept_there: BTreeSet<String> = w
            .divs
            .iter()
            .filter(|d| {
                d.army.as_ref().is_some_and(|a| holders.contains(a))
                    || d.state
                        .is_some_and(|s| apart.iter().any(|(_, st)| st.contains(&s)))
            })
            .map(|d| d.id.clone())
            .collect();
        // ... but inside its own stretch a division answers the defence: one standing there without
        // the holder's front takes any defence order, the holder's own only a lost state's retake
        // (nothing else can reach it). And nothing else marches INTO a stretch but by its
        // holder's front and the sizing's transfers: the way there crosses land that is not ours.
        // Every order dropped here is a row with its cause: none ends in silence.
        let target_state = |it: &control::Intent| -> Option<super::world::StateId> {
            let p = match it {
                control::Intent::Exploit { to }
                | control::Intent::Close { to }
                | control::Intent::Rail { to }
                | control::Intent::Withdraw { to } => *to,
                control::Intent::Wall { at }
                | control::Intent::Guard { at }
                | control::Intent::Reserve { at }
                | control::Intent::Man { at } => *at,
                _ => return None,
            };
            w.state_of_prov(p)
        };
        let stretch_of =
            |s: super::world::StateId| apart.iter().position(|(_, st)| st.contains(&s));
        // ATTACKING OUT OF A STRETCH IS ITS DEFENCE WHEN THE FORCE IS THERE FOR IT (a war bed: 363
        // closing-arm decisions out of the exclave, almost none became an order, the mobile army
        // attacking from it thinned; the closing arm's neck lies several provinces into the
        // enemy's land): a division standing on a stretch may be ordered by its operation into a
        // state the enemy holds while the divisions left standing there cover
        // the stretch's hold need (the front model's need of its borders: at war its need, before
        // it the war need); an unread enemy on one of its borders makes the need UNKNOWN: nobody
        // leaves, the row names it
        let mut spare: Vec<(Option<usize>, usize, usize, Vec<String>)> = apart
            .iter()
            .map(|(_, st)| {
                let segs: Vec<&super::front::Segment> = m
                    .segments
                    .iter()
                    .filter(|g| st.contains(&g.own_state))
                    .collect();
                let unread: Vec<String> = segs
                    .iter()
                    .filter(|g| g.enemy_seen.or(g.enemy).is_none())
                    .map(|g| g.key.clone())
                    .collect();
                let need: usize = segs
                    .iter()
                    .map(|g| {
                        if g.relation == super::front::Relation::War {
                            g.need
                        } else {
                            g.need.max(g.need_if_war)
                        }
                    })
                    .sum();
                let standing = w
                    .divs
                    .iter()
                    .filter(|d| d.state.is_some_and(|x| st.contains(&x)))
                    .count();
                (
                    (unread.is_empty()).then(|| standing.saturating_sub(need)),
                    need,
                    standing,
                    unread,
                )
            })
            .collect();
        let attacks_out = |here: Option<usize>, it: &control::Intent, cause: &str| -> bool {
            let (Some(h), Some(t)) = (here, target_state(it)) else {
                return false;
            };
            !cause.starts_with("defend:")
                && stretch_of(t).is_none()
                && w.states
                    .get(&t)
                    .and_then(|x| x.controller.as_ref())
                    .is_some_and(|c| w.enemies.contains(c))
                && h < apart.len()
        };
        let mut dropped: BTreeMap<(&'static str, String, Option<usize>), BTreeSet<String>> =
            BTreeMap::new();
        let mut out_of: BTreeMap<(usize, String), BTreeSet<String>> = BTreeMap::new();
        intents.retain(|d, (it, cause)| {
            let target = target_state(it).and_then(stretch_of);
            let div = w.divs.iter().find(|x| x.id == *d);
            let here = div.and_then(|x| x.state).and_then(stretch_of);
            let out = attacks_out(here, it, cause);
            let verdict = stretch_order(
                kept_there.contains(d),
                div.and_then(|x| x.army.as_ref())
                    .is_some_and(|a| holders.contains(a)),
                here,
                target,
                cause,
                out.then(|| here.and_then(|h| spare[h].0)),
            );
            if let Some(why) = verdict {
                dropped
                    .entry((why, cause.clone(), here))
                    .or_default()
                    .insert(d.clone());
            } else if out {
                if let Some(h) = here {
                    spare[h].0 = spare[h].0.map(|x| x.saturating_sub(1));
                    out_of
                        .entry((h, cause.clone()))
                        .or_default()
                        .insert(d.clone());
                }
            }
            verdict.is_none()
        });
        for ((h, cause), divisions) in out_of {
            if self.mem.stretch_rows.insert(format!(
                "stretch_attack_out|{h}|{cause}|{}",
                hour.div_euclid(DAY)
            )) {
                let (left, need, standing, _) = &spare[h];
                rep.records.push(json!({"kind": "stretch_attack_out", "hour": hour, "cause": cause, "op": apart[h].0, "states": apart[h].1, "went": divisions.len(), "divisions": divisions,
                    "need": need, "standing": standing, "spare_left": left,
                    "reason": "the operation attacks out of the stretch into the enemy's land with what stands above the stretch's hold need"}));
            }
        }
        for (h, (_, need, standing, unread)) in
            spare.iter().enumerate().filter(|(_, x)| !x.3.is_empty())
        {
            if dropped
                .keys()
                .any(|(why, _, at)| *why == "stretch_kept_need_unknown" && *at == Some(h))
                && self
                    .mem
                    .stretch_rows
                    .insert(format!("stretch_need_unknown|{h}|{}", hour.div_euclid(DAY)))
            {
                rep.records.push(json!({"kind": "stretch_need_unknown", "hour": hour, "op": apart[h].0, "states": apart[h].1, "need": need, "standing": standing, "enemy_unread": unread,
                    "reason": "the stretch's hold need is UNKNOWN (an enemy across it is unread): nobody attacks out of it"}));
            }
        }
        for ((why, cause, at), divisions) in dropped {
            if self
                .mem
                .stretch_rows
                .insert(format!("{why}|{cause}|{}", hour.div_euclid(DAY)))
            {
                // the stretch the kept stand on: its hold need, those standing there, what it may give
                let stretch = at.map(|h| json!({"op": apart[h].0, "states": apart[h].1, "need": spare[h].1, "standing": spare[h].2,
                    "spare": spare[h].0.map_or(json!("UNKNOWN"), |x| json!(x)), "enemy_unread": spare[h].3}));
                rep.records.push(json!({"kind": why, "hour": hour, "cause": cause, "dropped": divisions.len(), "divisions": divisions, "standing": kept_there.len(), "stretch": stretch,
                    "reason": match why {
                        "stretch_kept" => "divisions of a stretch's holder or standing on a stretch are not taken for another task",
                        "stretch_kept_need" => "an attack out of the stretch would leave it below its hold need: they stay",
                        "stretch_kept_need_unknown" => "an attack out of the stretch with its hold need UNKNOWN (an enemy across it unread): they stay",
                        _ => "the stretch has no land link to them: it is reached by its holder's front and the sizing's transfers only",
                    }}));
            }
        }
        // the active operations' group plans (one group front, one group offensive, executed);
        // their armies are never stood down on odds alone: a stop is the operation's, recorded
        rep.records
            .extend(super::ops::adopt_groups(&mut self.mem.ops, &w, hour));
        let mut gp =
            super::lines::group_plans(&self.mem.ops, &w, &m, &self.mem.ledger.group_objective);
        gp.mobile = self.mem.mobile_armies.clone();
        // the allocation's cover names the plans' covering armies (the group front holds them)
        let cover_states = self.mem.alloc.as_ref().map(|a| alloc::cover_states(a, &m));
        rep.records.extend(super::lines::covers_by_allocation(
            &mut gp,
            &w,
            cover_states.as_ref().map(Option::as_ref),
            &mut self.mem.ledger,
            hour,
        ));
        let split: BTreeSet<String> = gp
            .plans
            .iter()
            .filter(|p| !p.covers.is_empty())
            .flat_map(|p| p.armies.iter().filter(|a| !p.covers.contains(*a)).cloned())
            .collect();
        if split != self.mem.split_attackers {
            rep.records.push(json!({"kind": "group_split", "hour": hour,
                "plans": gp.plans.iter().map(|p| json!({"group": p.group, "covers": p.covers, "attackers": p.armies.iter().filter(|a| !p.covers.contains(*a)).collect::<Vec<_>>()})).collect::<Vec<_>>(),
                "reason": "the group front holds its covers; the attacking armies attack by their own fronts and arrows"}));
        }
        self.mem.split_attackers = split;
        // a cover group is never an operation's group (refused, counted, said)
        let cover = Cover::of(
            &w,
            self.structure_sides(plan, &w, &m),
            self.mem
                .war_due
                .iter()
                .chain(self.joiners.iter().filter(|_| !self.mem.war_due.is_empty()))
                .cloned()
                .collect(),
        );
        rep.records.extend(refuse_cover_plans(
            &mut gp,
            &cover,
            &mut self.mem.ledger,
            hour,
        ));
        self.mem.ledger.group_objective = gp
            .iter()
            .filter_map(|p| p.objective.map(|o| (p.group.clone(), o)))
            .collect();
        // A CAPITULATION RELEASES ITS PLANS: the group plans drawn against an enemy that has
        // capitulated are deleted and their armies pass the guard to the allocator's tasks
        super::capitulation::note_groups(
            &mut self.mem.cap,
            gp.iter().map(|p| (p.group.as_str(), p.enemies.as_slice())),
        );
        // a cover group standing on its border at war or due owns its front: the release reads the
        // same map the writer does (no release after a day of a front the writer then rewrites)
        let live_groups: BTreeSet<String> = gp
            .iter()
            .map(|p| p.group.clone())
            .chain(cover.holding(&w, &m))
            .collect();
        let (cap_orders, cap_rows) = super::capitulation::release(
            &mut self.mem.cap,
            &w,
            &live_groups,
            &mut self.mem.ledger,
            hour,
        );
        rep.war_path.extend(cap_orders.iter().map(|o| o.id.clone()));
        let mut cap_orders = cap_orders;
        rep.records.extend(cap_rows);
        // the stretches held apart are out of their operation's group front
        for p in gp.iter_mut() {
            for (_, states) in apart.iter().filter(|(op, _)| *op == p.op) {
                p.border.retain(|s| !states.contains(s));
            }
        }
        // a plan prepared ahead executes in time for the plan's dated declaration on its enemies
        // (the earliest dated row among them), with the planning figure in use for its row
        {
            let fig = self.mem.planning.clone().unwrap_or_default();
            let cap = plan["units"]["planning_cap"]
                .as_f64()
                .filter(|c| *c > 0.0)
                .unwrap_or(fig.max);
            for p in gp.iter_mut().filter(|p| p.ahead) {
                let declare_at = plan["diplomacy"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| {
                        r["action"].as_str() == Some("declare")
                            && r["target"]
                                .as_str()
                                .is_some_and(|t| p.enemies.iter().any(|e| e == t))
                    })
                    .filter_map(|r| crate::plan_predicate::date_hour(r["expect"].as_str()?))
                    .min();
                p.execute_ahead = Some(super::lines::ExecuteAhead {
                    declare_at,
                    planning_cap: cap,
                    planning_gain: fig.gain,
                });
            }
        }
        // THE DECLARATION RULE'S INPUT: per neighbour, the divisions missing at its war need. The
        // operation's target is ready once every group of the prepared operation stands fronted
        // on its border with its offensive (missing 0, "prepared"); any other border counts the
        // divisions standing and those the allocation sends there that arrive before the plan's
        // next dated declaration ("en_route"): a border filled by orders already given does not
        // hold the declaration (a live bed declared days late on divisions marching in)
        let targets: BTreeSet<String> = self
            .mem
            .ops
            .iter()
            .filter(|o| o.owns() && o.kind == Kind::Land)
            .flat_map(|o| o.enemies.iter().cloned())
            .collect();
        let next_declaration: Option<GameHour> = plan["diplomacy"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["action"].as_str() == Some("declare"))
            .filter_map(|r| crate::plan_predicate::date_hour(r["expect"].as_str()?))
            .filter(|at| *at >= hour)
            .min();
        {
            let ready = |p: &super::lines::GroupPlan| -> bool {
                let led = |k: &str| {
                    self.mem
                        .ledger
                        .sent
                        .get(&format!("group:{}|{k}", p.group))
                        .is_some_and(|x| x.state == control::SentState::Applied)
                };
                // a plan prepared ahead is ready only once it executes: the declaration follows its
                // execute, so the divisions move in the declaring hour
                if p.covers.is_empty() {
                    return (super::lines::group_front(&w, p) || led("front"))
                        && (super::lines::group_offensive(&w, p).is_some() || led("offensive"))
                        && (!p.ahead || super::lines::group_executing(&w, p) || led("execute"));
                }
                // a group held for its cover: each attacking army fronted with an offensive of its own
                p.armies
                    .iter()
                    .filter(|a| !p.covers.contains(a))
                    .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                    .filter(|a| !a.divs.is_empty())
                    .all(|a| {
                        let led = |k: &str| {
                            self.mem
                                .ledger
                                .sent
                                .get(&format!("army:{}|{k}", a.name))
                                .is_some_and(|x| x.state == control::SentState::Applied)
                        };
                        (a.orders.iter().any(|o| o.kind == "front") || led("front"))
                            && (a.orders.iter().any(|o| {
                                o.kind == "front"
                                    && o.children.iter().any(|c| c.kind == "offensive")
                            }) || led("offensive"))
                            && (!p.ahead || a.executing || led("execute"))
                    })
            };
            let mut tags: BTreeSet<&str> = BTreeSet::new();
            for sg in &m.segments {
                tags.insert(sg.tag.as_str());
            }
            for t in tags {
                let rows = m.coverage(&[t]);
                // THE DECLARATION CHECK'S INPUTS: per segment its HOLD need as the allocation holds it
                // (its hold quota and the front divisions it counts there: what the allocator can and
                // does man; a war bed's Poland declaration waited 42 days for the war need of the
                // attack, 144 divisions, that nothing would ever man), the war need where no
                // allocation was made; the divisions STANDING short of it (read there, never those
                // on their march); and the live land operations on this neighbour with their odds
                let hold_of = |key: &str, need: usize| -> usize {
                    match &self.mem.alloc {
                        Some(a) => {
                            a.quota.get(key).map_or(0, |q| q.0)
                                + a.covered.get(key).copied().unwrap_or(0)
                        }
                        None => need,
                    }
                    .min(need)
                };
                let segments: Vec<Value> = rows
                    .iter()
                    .map(|r| json!([r.0, r.1.name(), r.2, r.3, hold_of(&r.0, r.3)]))
                    .collect();
                let standing_short: usize = rows
                    .iter()
                    .map(|r| hold_of(&r.0, r.3).saturating_sub(r.2))
                    .sum();
                let operation = ops::readiness(&self.mem.ops, &m, t, fp.attack_confidence);
                if targets.contains(t) {
                    let theirs: Vec<&super::lines::GroupPlan> = gp
                        .iter()
                        .filter(|p| p.enemies.iter().any(|e| e == t))
                        .collect();
                    let prepared = !theirs.is_empty() && theirs.iter().all(|p| ready(p));
                    let short: usize = rows.iter().map(|r| r.3.saturating_sub(r.2)).sum();
                    // a plan prepared ahead and not executing holds the declaration by its divisions
                    // not yet executing (a border that holds its need is no reason to declare
                    // before the attack moves)
                    let waiting: usize = theirs
                        .iter()
                        .filter(|p| p.ahead)
                        .flat_map(|p| p.armies.iter().filter(|a| !p.covers.contains(*a)))
                        .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                        .filter(|a| !a.executing)
                        .map(|a| a.divs.len())
                        .sum();
                    // A PREPARED OPERATION DOES NOT HOLD AN EMPTY STATE (a war bed: a 6-division group
                    // offensive made a border with a war need of 42, two of its states empty, read
                    // "held"; both were lost on the second day): the target's border counts the
                    // divisions standing on each segment against its war need, prepared or not;
                    // the prepared plan only lifts the wait for its divisions not yet executing
                    let missing = if prepared { short } else { short.max(waiting) };
                    let war_short: Vec<Value> = rows
                        .iter()
                        .filter(|r| r.3 > r.2)
                        .map(|r| json!([r.0, r.2, r.3]))
                        .collect();
                    // the target's stretches split off the main border (as last sized: an hour old)
                    let cut: Vec<Value> = self
                        .mem
                        .stretch_cover
                        .iter()
                        .filter(|c| {
                            c["enemies"]
                                .as_array()
                                .is_some_and(|e| e.iter().any(|x| x == t))
                        })
                        .map(|c| {
                            let mut c = c.clone();
                            c["arrives_hour"] = c["arrives_in_hours"]
                                .as_f64()
                                .map_or(Value::Null, |h| json!(hour + h.ceil() as i64));
                            c
                        })
                        .collect();
                    rep.writes.push((format!("units:coverage:{t}"), json!({"hour": hour, "missing": missing, "held": missing == 0,
                        "prepared": prepared, "groups": theirs.iter().map(|p| p.group.as_str()).collect::<Vec<_>>(), "segments": segments,
                        "standing_short": standing_short, "war_short": short, "war_short_segments": war_short, "operation": operation, "stretches": cut})));
                    continue;
                }
                // divisions the allocation holds on each segment of this border, not there yet, that
                // arrive before the next dated declaration (none when no declaration is dated: no
                // time bounds their march)
                let mut en_route: BTreeMap<&str, usize> = BTreeMap::new();
                for sg in m.segments.iter().filter(|sg| sg.tag == t) {
                    let there: BTreeSet<&str> =
                        sg.own.iter().map(|i| w.divs[*i].id.as_str()).collect();
                    let n = a
                        .task
                        .iter()
                        .filter(|(d, k)| {
                            matches!(k, Task::Hold(x) if *x == sg.key)
                                && !there.contains(d.as_str())
                        })
                        .filter(|(d, _)| {
                            let Some(from) =
                                w.div_index.get(d.as_str()).and_then(|i| w.divs[*i].state)
                            else {
                                return false;
                            };
                            let Some(at) = next_declaration else {
                                return false;
                            };
                            let eta = if from == sg.own_state {
                                Some(0.0)
                            } else {
                                w.reserve_hours(from, sg.own_state).or_else(|| {
                                    super::march::straight_hours(
                                        &w,
                                        &w.march,
                                        &w.mover,
                                        from,
                                        sg.own_state,
                                    )
                                })
                            };
                            eta.is_some_and(|h| hour as f64 + h <= at as f64)
                        })
                        .count();
                    en_route.insert(sg.key.as_str(), n);
                }
                let missing: usize = rows
                    .iter()
                    .map(|r| {
                        r.3.saturating_sub(r.2 + en_route.get(r.0.as_str()).copied().unwrap_or(0))
                    })
                    .sum();
                rep.writes.push((format!("units:coverage:{t}"), json!({"hour": hour, "missing": missing, "held": missing == 0,
                    "prepared": false, "en_route": en_route.values().sum::<usize>(), "by": next_declaration, "segments": segments,
                    "standing_short": standing_short, "operation": operation})));
            }
        }
        // the operations running, for the core's speed writer: a war speed is held while one runs
        let axis_key = self
            .mem
            .alloc
            .as_ref()
            .and_then(|al| al.armour_axis.clone());
        let ops_now: Vec<Value> = gp.iter().map(|p| json!({"op": p.op, "group": p.group, "objective": p.objective, "enemies": p.enemies, "border": p.border,
            "ahead": p.ahead, "deadline": p.deadline, "armies": p.armies, "declare_at": p.execute_ahead.as_ref().and_then(|e| e.declare_at),
            "main_axis": super::mobile_army::op_main_axis(&m, axis_key.as_ref(), &p.enemies)})).collect();
        // an order pending past its settle is judged from the armies read, never left for ever
        rep.records
            .extend(self.mem.ledger.judge_stale(&w, hour, DAY));
        let mut cp = ControlParams::from_plan(plan);
        let now_grouped: BTreeSet<String> =
            gp.iter().flat_map(|p| p.armies.iter().cloned()).collect();
        // (a group holding a cover takes no group order until it is split: its armies stay free
        // for the structure to split it, never for the allocation to strip them)
        let splitting: BTreeSet<String> = gp
            .iter()
            .filter(|p| !p.covers.is_empty())
            .flat_map(|p| p.armies.iter().cloned())
            .collect();
        cp.never_stop = now_grouped.union(&self.mem.group_armies).cloned().collect();
        cp.mobile = self
            .mem
            .mobile_armies
            .iter()
            .filter_map(|a| {
                w.army_index
                    .get(a)
                    .and_then(|i| w.armies[*i].group.clone())
                    .map(|g| (g, a.clone()))
            })
            .collect();
        // the armies of a group whose plan stands (its front read, or ours sent and not refused):
        // no rule of this lane moves or re-plans them; the group's own orders do (the emit guard
        // refuses whatever still names them)
        self.mem.attacking_armies = self.attacking_armies(&w);
        let gfacts = self.group_facts(pic);
        let planned_armies: BTreeSet<String> = gfacts
            .group_of
            .iter()
            .filter(|(_, g)| gfacts.planned.contains(*g))
            .map(|(a, _)| a.clone())
            .collect();
        cp.never_stop.extend(planned_armies.iter().cloned());
        cp.never_stop.extend(holders.iter().cloned());
        // EACH STRETCH'S HOLDER IS SIZED (from the lead on, before the group forms): divisions from
        // armies outside any group, nearest by march, up to its war need; never from an army of a
        // group, one kept for another task, or (at war) one standing on a hostile border
        let hostile = super::lines::hostile_border(&m);
        let mut sized: BTreeMap<String, super::stretch::Sizing> = BTreeMap::new();
        let mut size_orders: Vec<Order> = Vec::new();
        // (a war bed: the cover formed for the guarantor's border, an army of its own, was taken
        // whole into the cut-off part's holder two days later and the border kept 1 of 5: an army
        // carrying a division the allocation holds on a border gives none to a stretch)
        let hold_ids: BTreeSet<&str> = a
            .task
            .iter()
            .filter(|(_, t)| matches!(t, Task::Hold(_)))
            .map(|(d, _)| d.as_str())
            .collect();
        for st in &stretches {
            let may_give = |a: &super::world::Army| {
                !cp.never_stop.contains(&a.name)
                    && !out.task_armies.contains(&a.name)
                    && !holders.contains(&a.name)
                    && a.states.keys().all(|s| !hostile.contains(s))
                    && !a
                        .divs
                        .iter()
                        .any(|i| hold_ids.contains(w.divs[*i].id.as_str()))
            };
            // no division moves on a need computed from an incomplete read: the states read (each
            // enemy state's divisions and controllers) must have answered (a live bed: the first
            // pictures counted the whole enemy army against the stretch, need 98, and 13 divisions
            // were moved in before the read corrected it to 2)
            if self.mem.states_day.is_none() {
                if self.mem.stretch_rows.insert(format!(
                    "{}|size_waits|{}",
                    st.op,
                    hour.div_euclid(DAY)
                )) {
                    rep.records.push(json!({"kind": "stretch_size_waits", "operation": st.op, "hour": hour, "states": st.states,
                        "reason": "no states read has answered yet: the enemy next to the stretch is not read state by state, so its need is not sized"}));
                }
                continue;
            }
            let Some(sz) = super::stretch::size(&w, st, &self.mem.ports, may_give) else {
                continue;
            };
            let key = format!(
                "{}|sized|{:?}|{}|{}|{:?}",
                st.op, st.states, sz.taken, sz.short, sz.front_states
            );
            if self.mem.stretch_rows.insert(key) {
                // IN TIME: what is sent arrives by its march; the row says whether before the
                // planned war on the stretch's enemy (the plan's dated declaration)
                let mut row = super::stretch::sized_row(&sz, &st.op, &st.states, hour);
                let war_at = declare_rows(plan)
                    .filter(|(t, at)| st.enemies.contains(t) && *at >= hour)
                    .map(|(_, at)| at)
                    .min();
                let arrives = super::stretch::arrives(&sz, hour);
                row["arrives_hour"] = json!(arrives);
                row["war_hour"] = json!(war_at);
                row["in_time"] = json!(arrives.zip(war_at).map(|(a, w)| a <= w));
                rep.records.push(row);
            }
            for (from, divs, _) in &sz.transfers {
                let key = format!("army:{from}|stretch_size|{}", sz.army);
                let cause = format!("{}:stretch:{:?}:{}", st.op, st.states, divs.join(","));
                // (the structure's rule: an applied transfer is not sent again for a game week on
                // the same cause; a read showing it undone in that time is a changed cause)
                if !self.mem.ledger.may_send(&key, &cause, hour, 7 * DAY) {
                    continue;
                }
                let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                self.mem.ledger.sent.insert(
                    key,
                    control::Sent {
                        hour,
                        cause: cause.clone(),
                        state: control::SentState::Pending,
                        order_id: id.clone(),
                    },
                );
                // the donor is left alone by this pass's structure (a merge would take it away)
                out.busy.insert(from.clone());
                size_orders.push(Order {
                    id,
                    lane: control::LANE,
                    tool: "hoi4_army_detach".into(),
                    args: json!({"army": from, "divisions": divs, "into": sz.army}),
                    objects: vec![format!("army:{from}")],
                    cause,
                    value: 5.0,
                    expect: None,
                    undoes: vec![],
                });
            }
            sized.insert(sz.army.clone(), sz);
        }
        // each stretch's cover for the next declaration check (its holder as sized this hour)
        self.mem.stretch_cover = split_all
            .iter()
            .map(|st| {
                let held = stretches
                    .iter()
                    .find(|x| x.op == st.op && x.states == st.states)
                    .unwrap_or(st);
                super::stretch::cover(&w, held, self.mem.states_day.is_some())
            })
            .collect();
        rep.writes
            .push(("units:group_plans".to_string(), gfacts.json()));
        self.mem.group_armies = now_grouped;
        for p in &gp {
            for a in &p.armies {
                if let Some((false, why)) = out.armies_want.get(a) {
                    // once a game day per army and cause (a live bed: 7,020 rows, one every picture)
                    if self.mem.stretch_rows.insert(format!(
                        "stop|{}|{a}|{why}|{}",
                        p.op,
                        hour.div_euclid(DAY)
                    )) {
                        rep.records.push(json!({"kind": "operation_stop", "operation": p.op, "army": a, "hour": hour, "reason": why}));
                    }
                }
            }
        }
        // the stretch sizing's transfers are the one decision for their divisions this pass
        cp.sized_into = gathered.clone();
        cp.sized_into.extend(sized.values().flat_map(|z| {
            z.transfers
                .iter()
                .flat_map(move |(_, ds, _)| ds.iter().map(move |d| (d.clone(), z.army.clone())))
        }));
        // at war the cover leaves an army on a plan only for a gain above its reset (the
        // structure's weighing below, per division): the armies' resets and the borders' lack
        if !w.enemies.is_empty() {
            let fig = self.mem.planning.clone().unwrap_or_default();
            let cap = plan["units"]["planning_cap"]
                .as_f64()
                .filter(|c| *c > 0.0)
                .unwrap_or(fig.max);
            for x in &w.armies {
                let on_plan = x.executing
                    || x.orders.iter().any(|o| o.kind == "front")
                    || x.group.as_ref().is_some_and(|g| {
                        w.groups
                            .iter()
                            .any(|y| &y.name == g && y.orders.iter().any(|o| o.kind == "front"))
                    });
                if on_plan {
                    let share = if cap > 0.0 {
                        (x.planning / cap).min(1.0)
                    } else {
                        1.0
                    };
                    cp.cover_reset
                        .insert(x.name.clone(), share + if x.executing { 1.0 } else { 0.0 });
                }
            }
            cp.cover_at_war = true;
            cp.cover_short = m
                .segments
                .iter()
                .map(|g| (g.key.clone(), g.need.saturating_sub(g.own.len())))
                .collect();
        }
        let mut hops = Hops::new(&w);
        let c = control::control_with(
            &w,
            &m,
            &a,
            &intents,
            &out.armies_want,
            &cp,
            &mut self.mem.ledger,
            &mut hops,
            hour,
        );
        for r in &c.weighed {
            if self.mem.stretch_rows.insert(format!(
                "cover_at_war|{}|{}|{}|{}",
                r["army"],
                r["division"],
                r["chosen"],
                hour.div_euclid(DAY)
            )) {
                rep.records.push(r.clone());
            }
        }
        // each division whose allocation or operation order yielded to a sizing: one row a game
        // day with what was decided for it, and why it waits
        for (d, why) in c.held.iter().filter(|(d, _)| cp.sized_into.contains_key(d)) {
            if self
                .mem
                .stretch_rows
                .insert(format!("sized_over|{d}|{}", hour.div_euclid(DAY)))
            {
                let task = a.task.get(d).map(|t| format!("{t:?}"));
                rep.records.push(json!({"kind": "stretch_sized_first", "hour": hour, "division": d, "into": cp.sized_into[d], "allocation_task": task,
                    "chosen": "sizing", "reason": why}));
            }
        }
        // a direct division order control could not send is closed now with its reason
        for (d, why) in &c.held {
            if intents
                .get(d)
                .is_some_and(|(_, cause)| cause.starts_with(super::micro::CAUSE))
            {
                if let Some(r) = super::micro::held(&mut self.mem.micro, d, why, hour) {
                    rep.records.push(r);
                }
            }
        }
        let t_control = t0.elapsed().as_secs_f64() * 1e3;
        // a defence or a march to a border that control could not order is said (once a game
        // day) and the next defence answer goes around it
        for (d, why) in &c.held {
            let Some((_, cause)) = intents.get(d) else {
                continue;
            };
            if !(cause.starts_with("defend:") || cause.ends_with(":march")) {
                continue;
            }
            if cause.starts_with("defend:") && !why.contains("damped") {
                self.mem.defend_held.insert(d.clone(), hour);
            }
            if self
                .mem
                .stretch_rows
                .insert(format!("held|{d}|{cause}|{}", hour.div_euclid(DAY)))
            {
                rep.records.push(json!({"kind": "fault", "fault": "defence_order_held", "code": "defence_order_held", "hour": hour, "division": d,
                    "cause": cause, "chosen": "answer_around", "reason": why}));
            }
        }
        rep.orders = c.orders.clone();
        rep.orders.append(&mut cap_orders);
        // (the holder's sizing is the war path's before the war; at war a transfer is not)
        let at_war_now = !w.enemies.is_empty();
        rep.at_war = at_war_now;
        if !at_war_now {
            rep.war_path
                .extend(size_orders.iter().map(|o| o.id.clone()));
        }
        rep.orders.extend(size_orders);
        // a holder's formation goes at war too (it strips nothing: the divisions stand there, or
        // come from an army with no task off any hostile border)
        rep.war_path
            .extend(form_orders.iter().map(|o| o.id.clone()));
        rep.orders.extend(form_orders);
        // command structure once a game day
        let army_set: BTreeSet<String> = w
            .armies
            .iter()
            .filter(|a| !a.divs.is_empty())
            .map(|a| a.name.clone())
            .collect();
        // never on a world that structure orders still in flight will change (merges of armies
        // already merged were refused army_unknown, merges past the cap over_cap)
        let structure_in_flight = self.mem.ledger.sent.iter().any(|(k, s)| {
            s.state == control::SentState::Pending
                && hour - s.hour < 24
                && ["|merge|", "|spill|", "|group", "|join|"]
                    .iter()
                    .any(|t| k.contains(t))
        });
        // ... nor before the read shows the last structure orders settled: a merge Applied while
        // the armies read still lists its source with divisions, a group or join whose armies
        // are not yet in one group (live beds: 12 and 14 merges refused army_unknown, 4 over_cap:
        // decided on a read from before the previous merges took effect)
        let unsettled: Vec<String> = self
            .mem
            .ledger
            .sent
            .iter()
            .filter(|(_, s)| s.state == control::SentState::Applied && hour - s.hour < DAY)
            .filter_map(|(k, _)| {
                let obj = k.strip_prefix("army:")?;
                if let Some((from, _)) = obj.split_once("|merge|") {
                    let shown = w
                        .army_index
                        .get(from)
                        .is_none_or(|i| w.armies[*i].divs.is_empty());
                    return (!shown).then(|| k.clone());
                }
                let armies: Vec<&str> = if let Some((a, _)) = obj.split_once("|join|") {
                    a.split('+').collect()
                } else {
                    obj.strip_suffix("|group")?.split('+').collect()
                };
                let groups: BTreeSet<Option<&str>> = armies
                    .iter()
                    .map(|a| {
                        w.army_index
                            .get(*a)
                            .and_then(|i| w.armies[*i].group.as_deref())
                    })
                    .collect();
                let shown = groups.len() == 1 && !groups.contains(&None);
                (!shown).then(|| k.clone())
            })
            .collect();
        // PREPARE WAITS FOR ITS STRUCTURE (an army past Prepare is busy for the structure pass, so
        // an operation that left Prepare in the war's first hour never got its group): an
        // operation's structure has settled once a group plan of its own covers every present
        // army, each read in that plan's group, and no structure order naming one is pending
        // or not yet shown by the read
        self.mem.settled_ops = self
            .mem
            .ops
            .iter()
            .filter(|op| op.owns() && op.kind == Kind::Land)
            .filter(|op| {
                let present: Vec<&super::world::Army> = op
                    .armies()
                    .iter()
                    .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                    .collect();
                // ... or the last structure pass over these armies had nothing left it is allowed
                // to do for the army (a campaign game: 85 of 85 Prepare rows unsettled because one
                // army had no group while the standing group plan held every structure order)
                let wants = self
                    .mem
                    .structure_wants
                    .as_ref()
                    .filter(|_| self.mem.structure_armies == army_set);
                let covered = structure_covers(&op.id, &present, &gp, wants);
                let named = |k: &str| present.iter().any(|a| k.contains(a.name.as_str()));
                let pending = self.mem.ledger.sent.iter().any(|(k, s)| {
                    s.state == control::SentState::Pending
                        && hour - s.hour < DAY
                        && ["|merge|", "|spill|", "|group", "|join|", "|detach|"]
                            .iter()
                            .any(|t| k.contains(t))
                        && named(k)
                });
                !present.is_empty() && covered && !pending && !unsettled.iter().any(|k| named(k))
            })
            .map(|op| op.id.clone())
            .collect();
        if !unsettled.is_empty() && self.mem.structure_day.is_none_or(|d| hour - d >= DAY) {
            rep.records.push(json!({"kind": "command_structure", "hour": hour, "chosen": "wait",
                "reason": format!("the read does not show {} structure orders settled yet: {}", unsettled.len(), unsettled.join(", "))}));
        }
        if (self.mem.structure_day.is_none_or(|d| hour - d >= DAY)
            || army_set != self.mem.structure_armies)
            && !structure_in_flight
            && unsettled.is_empty()
            && offered("structure", &caps).is_ok()
        {
            self.mem.structure_day = Some(hour);
            self.mem.structure_armies = army_set;
            // by border and role: the land operations' targets are attacked, every other
            // neighbour with divisions across keeps its cover
            let sides = self.structure_sides(plan, &w, &m);
            // A CUT-OFF PART'S ARMY IS NEVER GROUPED (4 of 4 war beds: the structure pass joined
            // the exclave's 21-division army into the main group the hour the war was prepared;
            // the group's front spread it over the main border and the exclave fell): an army
            // standing mostly on land cut off from the rest, or holding a stretch, is kept out
            // of the structure (never joined, merged away or stripped)
            let apart_armies = alloc::apart_armies(&w, &mut Hops::new(&w));
            let mut kept_out = out.task_armies.clone();
            kept_out.extend(apart_armies.keys().cloned());
            kept_out.extend(holders.iter().cloned());
            // A FORMED COVER IS NEVER GROUPED BACK (a war bed: the three divisions the allocation
            // held on the guarantor's border left the group's army into an army of their own; the
            // next structure pass joined that army into the same group "without a field marshal",
            // its front took them into the attack and the border kept 1 of 5 on the declaration
            // day): an army most of whose divisions the allocation holds on a border stays out of
            // the structure (never joined, merged away or stripped) while the hold stands
            let hold_ids: BTreeSet<&str> = a
                .task
                .iter()
                .filter(|(_, t)| matches!(t, Task::Hold(_)))
                .map(|(d, _)| d.as_str())
                .collect();
            let cover_armies = alloc::cover_armies(&w, &hold_ids, &self.mem.cover_armies);
            self.mem.cover_armies = cover_armies.iter().cloned().collect();
            if !cover_armies.is_empty()
                && self.mem.stretch_rows.insert(format!(
                    "structure_cover|{:?}|{}",
                    cover_armies,
                    hour.div_euclid(DAY)
                ))
            {
                rep.records.push(json!({"kind": "structure_kept_cover", "hour": hour, "armies": cover_armies, "chosen": "kept",
                    "reason": "most divisions of these armies are held on a border by the allocation (wherever they stand now): no structure order groups, merges or strips them"}));
            }
            kept_out.extend(cover_armies);
            if !apart_armies.is_empty()
                && self.mem.stretch_rows.insert(format!(
                    "structure_apart|{:?}|{}",
                    apart_armies,
                    hour.div_euclid(DAY)
                ))
            {
                rep.records.push(json!({"kind": "structure_kept_apart", "hour": hour, "armies": apart_armies, "chosen": "kept",
                    "reason": "these armies stand mostly on land cut off from the rest: no structure order groups, merges or strips them"}));
            }
            let mut sp = alloc::structure_sided(
                &w,
                &kept_out,
                &out.busy,
                &alloc::hold_needs(&w, &m),
                &sides,
            );
            // at war the structure never strips a border: a merge or transfer out of an army on a
            // hostile border state goes only to an army on the same piece (a shared state);
            // armies behind the line move freely (a live 1939 war bed: East Prussia uncovered while armies
            // re-formed, Poland walked into an empty German state)
            let border = super::lines::hostile_border(&m);
            // no division leaves an operation's group for an army outside it while it runs
            // (an army of a mixed group is free for its split, unless its group's plan stands)
            let grouped: BTreeSet<String> = cp
                .never_stop
                .iter()
                .filter(|a| !splitting.contains(*a) || planned_armies.contains(*a))
                .cloned()
                .collect();
            sp.orders.retain(|(o, why)| match o {
                StructOrder::Merge { from, into } | StructOrder::Detach { from, into, .. } if grouped.contains(from) && !grouped.contains(into) => {
                    self.mem.held_structure.push(format!("{from} -> {into} held: {from} is in a running operation's group: {why}"));
                    false
                }
                // no reshaping touches an army of a group whose plan stands, inside the group or
                // into it (a live bed: 37 merges and detaches after the group offensive emptied
                // the group's root)
                // (the operations' groups count from this hour: their front goes this hour)
                StructOrder::Merge { from, into } | StructOrder::Detach { from, into, .. } if grouped.contains(from) || grouped.contains(into) => {
                    self.mem.held_structure.push(format!("{from} -> {into} held: a group whose plan stands owns its armies: {why}"));
                    false
                }
                StructOrder::Group { armies } | StructOrder::Join { armies, .. } if armies.iter().any(|a| grouped.contains(a)) => {
                    self.mem.held_structure.push(format!("{armies:?} held: an army of a group whose plan stands does not change group: {why}"));
                    false
                }
                _ => true,
            });
            // an army whose plan is drawn or executing is not reshaped: a merge or a detach from
            // or into it resets its divisions' planning (live beds: attacks executed at planning
            // 0.08-0.26 after detaches and merges inside the attacking armies)
            if super::layout::LayoutParams::from_plan(plan).keep_planned_armies {
                sp.orders.retain(|(o, why)| match o {
                    StructOrder::Merge { from, into } | StructOrder::Detach { from, into, .. }
                        if super::layout::planned(&w, from) || super::layout::planned(&w, into) =>
                    {
                        self.mem.held_structure.push(format!("{from} -> {into} held: an army of it has its plan drawn or executing: {why}"));
                        false
                    }
                    _ => true,
                });
            }
            // THE MOBILE ARMY OF THE OPERATION ON THE MAIN AXIS (owner, "Attack width"): which army
            // of the operation attacking the axis gathers the ready fast divisions (from every army
            // not attacking elsewhere, as far as the hold need of what they leave allows).
            // A RUNNING ATTACK IS NOT REDRAWN BECAUSE THE AXIS MOVED: a mobile army whose own offensive
            // reads with divisions stays mobile (its own front and arrow) while the axis score moves
            let kept: BTreeSet<String> = self
                .mem
                .mobile_armies
                .intersection(&self.mem.attacking_armies)
                .cloned()
                .collect();
            let (mobile, mrows) = super::mobile_army::plan(
                &w,
                &super::mobile_army::Inputs {
                    m: &m,
                    plans: &gp.plans,
                    ops: &self.mem.ops,
                    alloc: self.mem.alloc.as_ref(),
                    kept: &kept,
                },
            );
            self.mem.mobile_armies = mobile.iter().map(|p| p.army.clone()).chain(kept).collect();
            rep.records.extend(mrows.into_iter().map(|mut r| {
                r["hour"] = json!(hour);
                r["orders"] = json!("detach: ready fast divisions in from the armies not attacking elsewhere (within each state's hold need), line divisions out to the operation's room (the guard passes a detach with the mobile army at one end)");
                r
            }));
            let mobile_orders: Vec<(StructOrder, String)> = mobile
                .iter()
                .flat_map(|p| {
                    let ins = p.into.iter().map(|(from, d)| {
                        (
                            StructOrder::Detach {
                                from: from.clone(),
                                into: p.army.clone(),
                                divisions: d.clone(),
                            },
                            format!(
                                "mobile army {} of {} gathers the fast divisions on the main axis",
                                p.army, p.op
                            ),
                        )
                    });
                    // THE CAUSE NAMES THE DIVISIONS (a war bed: the ledger keys a detach by its two armies, so
                    // the first line divisions out stood "applied" and every later shed to the same
                    // army was the same order on the same cause: 35 decided, 1 sent; the mobile army
                    // kept 11 line divisions the whole war)
                    let outs = p.out.iter().map(|(to, d)| {
                        (
                            StructOrder::Detach {
                                from: p.army.clone(),
                                into: to.clone(),
                                divisions: d.clone(),
                            },
                            super::mobile_army::shed_cause(&p.army, to, d),
                        )
                    });
                    ins.chain(outs).collect::<Vec<_>>()
                })
                .collect();
            if !border.is_empty() {
                let stands = |n: &str| {
                    w.army_index
                        .get(n)
                        .map(|i| {
                            w.armies[*i]
                                .states
                                .keys()
                                .copied()
                                .collect::<BTreeSet<u32>>()
                        })
                        .unwrap_or_default()
                };
                sp.orders.retain(|(o, why)| {
                    let (from, into) = match o {
                        StructOrder::Merge { from, into }
                        | StructOrder::Detach { from, into, .. } => (from, into),
                        _ => return true,
                    };
                    let f = stands(from);
                    // (a new army of the divisions where they stand strips nothing)
                    let keep =
                        into.is_empty() || f.is_disjoint(&border) || !f.is_disjoint(&stands(into));
                    if !keep {
                        self.mem.held_structure.push(format!(
                            "{from} -> {into} held at war (it would strip the border): {why}"
                        ));
                    }
                    keep
                });
            }
            // STRUCTURE IS FROZEN ONCE THE WAR RUNS (a live war bed: 21 detaches, merges and group
            // joins in the war's first two weeks against none in the winning runs; each resets the
            // planning of the divisions it moves and stops an executing attack): at war an order
            // that moves divisions of an army on a plan (a front in the read, or executing) goes
            // only when what it gains is worth more than what it resets, both in divisions: the
            // reset is each moved division's planning against the cap in use, plus one for each
            // taken out of an executing attack; the gain is the divisions it brings to a border at
            // war short of its need; a group order that brings divisions under a group plan
            // where none stands for them (and the cover detach that lets that group form) always
            // goes: without the group no front or offensive carries them. The lane has no gain to set against a reset for a
            // remnant, an army over its limit or a join into a group whose plan stands (gain 0,
            // never above a reset, even one of 0 planning: the line is redrawn all the same):
            // those wait for the plan to end. One row per
            // order and game day says which and the comparison.
            if at_war_now {
                let fig = self.mem.planning.clone().unwrap_or_default();
                let cap = plan["units"]["planning_cap"]
                    .as_f64()
                    .filter(|c| *c > 0.0)
                    .unwrap_or(fig.max);
                let army = |n: &str| w.army_index.get(n).map(|i| &w.armies[*i]);
                let on_plan = |a: &super::world::Army| {
                    a.executing
                        || a.orders.iter().any(|o| o.kind == "front")
                        || a.group.as_ref().is_some_and(|g| {
                            w.groups
                                .iter()
                                .any(|x| &x.name == g && x.orders.iter().any(|o| o.kind == "front"))
                        })
                };
                let reset = |n: &str, k: usize| -> f64 {
                    army(n).filter(|a| on_plan(a)).map_or(0.0, |a| {
                        k as f64
                            * ((a.planning / cap).min(1.0) + if a.executing { 1.0 } else { 0.0 })
                    })
                };
                // divisions a war border is short of its need where the army stands
                let short_at = |n: &str| -> usize {
                    let Some(a) = army(n) else { return 0 };
                    m.segments
                        .iter()
                        .filter(|g| {
                            g.relation == super::front::Relation::War
                                && a.states.contains_key(&g.own_state)
                        })
                        .map(|g| g.need.saturating_sub(g.own.len()))
                        .sum()
                };
                let day = hour.div_euclid(DAY);
                let mut rows: Vec<Value> = Vec::new();
                sp.orders.retain(|(o, why)| {
                    let planned = |n: &str| army(n).is_some_and(on_plan);
                    let (moved, from, cost, gain, on): (usize, String, f64, f64, bool) = match o {
                        StructOrder::Merge { from, into } => {
                            let k = army(from).map_or(0, |a| a.divs.len());
                            (k, from.clone(), reset(from, k), k.min(short_at(into)) as f64, planned(from))
                        }
                        StructOrder::Detach { from, into, divisions } => {
                            let k = divisions.len();
                            // (no `into`: a new army of the divisions where they stand)
                            let to = if into.is_empty() { from } else { into };
                            // (a cover leaving an army in no group plan: the step that lets the
                            // operation's group form, its divisions under a plan where none stands)
                            let forming = into.is_empty() && !gp.iter().any(|p| p.armies.contains(from.as_str()));
                            let gain = if forming { f64::INFINITY } else if into.is_empty() { 0.0 } else { k.min(short_at(to)) as f64 };
                            (k, from.clone(), reset(from, k), gain, planned(from))
                        }
                        // a group of its own, or a join into a group no plan stands on, brings its
                        // divisions under a group plan (the group is part of the operation); a join
                        // into a group whose plan stands gains nothing the army's own attack lacks
                        StructOrder::Group { armies } | StructOrder::Join { armies, .. } => {
                            let k: usize = armies.iter().filter_map(|n| army(n)).map(|a| a.divs.len()).sum();
                            let into_plan = matches!(o, StructOrder::Join { group, .. } if gp.iter().any(|p| &p.group == group));
                            // (no group plan stands for these divisions: the group is the
                            // operation's plan itself, worth more than any reset, since without it
                            // no front or offensive carries them; the bed of a war read from its
                            // first hour formed no group at all when the join was weighed by
                            // its divisions against their running attacks)
                            let gain = if into_plan { 0.0 } else { f64::INFINITY };
                            (k, armies.join("+"), armies.iter().map(|n| reset(n, army(n).map_or(0, |a| a.divs.len()))).sum(), gain, armies.iter().any(|n| planned(n)))
                        }
                    };
                    // (an army on no plan reshapes freely; one on a plan only for a gain above its reset)
                    let send = !on || gain > cost;
                    if on && self.mem.stretch_rows.insert(format!("structure_at_war|{from}|{why}|{day}")) {
                        rows.push(json!({"kind": "structure_at_war", "hour": hour, "chosen": if send { "send" } else { "hold" }, "army": from, "divisions": moved,
                            "resets": (cost * 10.0).round() / 10.0, "gains": if gain.is_finite() { json!(gain) } else { json!("the group plan") }, "planning_cap": cap, "order": why,
                            "reason": if send { "at war: the divisions it brings to a border short of its need are worth more than the planning and attack it resets" }
                                else { "at war: the order gains no more than the planning and attack it resets on an army on a plan; it waits for the plan to end" }}));
                    }
                    send
                });
                rep.records.extend(rows);
            }
            // the mobile plan's detaches go after the reshaping guards above (the one exception to
            // them: inside the group, never a division in battle, the source keeps its front)
            sp.orders.extend(mobile_orders);
            // THE GROUP HAS PRIORITY OVER RESHAPING (a live bed: the group held "to the next pass"
            // 94 times because some army was reshaped in every pass; no group ever formed): a pass
            // that forms a group forms it from the armies as they stand and sends no merge or
            // detach touching those armies; reshaping (which the game allows inside a group) comes
            // on a later pass. (A group naming an army merged away in the same pass was refused
            // army_unknown: that merge is the one not sent.)
            let grouping: BTreeSet<String> = sp
                .orders
                .iter()
                .flat_map(|(o, _)| match o {
                    StructOrder::Group { armies } | StructOrder::Join { armies, .. } => {
                        armies.clone()
                    }
                    _ => vec![],
                })
                .collect();
            if !grouping.is_empty() {
                let before = sp.orders.len();
                sp.orders.retain(|(o, why)| match o {
                    StructOrder::Merge { from, into } | StructOrder::Detach { from, into, .. }
                        if grouping.contains(from) || grouping.contains(into) =>
                    {
                        self.mem.held_structure.push(format!(
                            "{from} -> {into} held: the group of its armies forms first ({why})"
                        ));
                        false
                    }
                    _ => true,
                });
                // the held reshaping goes on the pass after the read shows the group (the guards
                // above wait for it), not a day later
                if sp.orders.len() < before {
                    self.mem.structure_day = None;
                }
            }
            for h in std::mem::take(&mut self.mem.held_structure) {
                rep.records.push(json!({"kind": "command_structure", "hour": hour, "chosen": "hold", "reason": h}));
            }
            // the armies this pass may still reshape (an order deferred to a later pass counts)
            self.mem.structure_wants = Some(
                sp.orders
                    .iter()
                    .flat_map(|(o, _)| match o {
                        StructOrder::Merge { from, into }
                        | StructOrder::Detach { from, into, .. } => {
                            vec![from.clone(), into.clone()]
                        }
                        StructOrder::Group { armies } => armies.clone(),
                        StructOrder::Join { armies, group } => armies
                            .iter()
                            .cloned()
                            .chain(std::iter::once(group.clone()))
                            .collect(),
                    })
                    .filter(|a| !a.is_empty())
                    .collect(),
            );
            // ONE STRUCTURE ORDER SET A PASS, NO TWO ON THE SAME ARMIES (a live bed: two groups
            // created in one hour from overlapping armies, one left nearly empty; merges then
            // refused army_unknown on armies an earlier order had changed): an order naming an
            // army an earlier order of this pass names waits for the next pass's read
            let mut named: BTreeSet<String> = BTreeSet::new();
            let mut held_now: Vec<String> = Vec::new();
            sp.orders.retain(|(o, why)| {
                let armies: Vec<String> = match o {
                    StructOrder::Merge { from, into } | StructOrder::Detach { from, into, .. } => [from, into].into_iter().filter(|a| !a.is_empty()).cloned().collect(),
                    StructOrder::Group { armies } => armies.clone(),
                    StructOrder::Join { armies, group } => armies.iter().cloned().chain(std::iter::once(group.clone())).collect(),
                };
                if armies.iter().any(|a| named.contains(a)) {
                    held_now.push(format!("{armies:?} held to the next pass: an earlier order of this pass names one of them ({why})"));
                    return false;
                }
                named.extend(armies);
                true
            });
            for h in held_now {
                rep.records.push(json!({"kind": "command_structure", "hour": hour, "chosen": "hold", "reason": h}));
            }
            for (o, why) in sp.orders {
                let (tool, args, key) = match &o {
                    StructOrder::Merge { from, into } => (
                        "hoi4_army_merge",
                        json!({"source": from, "target": into}),
                        format!("army:{from}|merge|{into}"),
                    ),
                    // (no `into`: a new army of the divisions, outside any group)
                    StructOrder::Detach {
                        from,
                        into,
                        divisions,
                    } if into.is_empty() => (
                        "hoi4_army_detach",
                        json!({"army": from, "divisions": divisions}),
                        format!(
                            "army:{from}|cover|{}",
                            divisions.first().map_or("", String::as_str)
                        ),
                    ),
                    StructOrder::Detach {
                        from,
                        into,
                        divisions,
                    } => (
                        "hoi4_army_detach",
                        json!({"army": from, "divisions": divisions, "into": into}),
                        format!("army:{from}|spill|{into}"),
                    ),
                    StructOrder::Group { armies } => (
                        "hoi4_army_group_create",
                        json!({"armies": armies}),
                        format!("army:{}|group", armies.join("+")),
                    ),
                    StructOrder::Join { armies, group } => (
                        "hoi4_army_group_create",
                        json!({"armies": armies, "group": group}),
                        format!("army:{}|join|{group}", armies.join("+")),
                    ),
                };
                // A STRUCTURE ORDER THE READ DOES NOT SHOW IS DECIDED AGAIN FROM THE READ (a live
                // war bed: the group create answered not applied, then dropped stale before its
                // post; the same cause stood refused and the group was never ordered again in 18
                // game days, the war fought with no group front and no offensive): the structure
                // step orders only what the read still lacks, so a row of the same order a game
                // day old, refused, or applied before the war (at war an applied reshaping waits
                // for its plan: a read that lags it must not reset a running attack twice), did
                // not take effect: it goes again now
                if self.mem.ledger.sent.get(&key).is_some_and(|s| {
                    hour - s.hour >= DAY
                        && (matches!(s.state, control::SentState::Refused(_))
                            || (s.state == control::SentState::Applied && !at_war_now))
                }) {
                    rep.records.push(json!({"kind": "structure_again", "hour": hour, "order": tool, "args": args, "reason": why,
                        "sent": self.mem.ledger.sent.get(&key).map(|s| s.hour),
                        "why": "decided a game day or more ago and the read still lacks it: decided again from the read as it is"}));
                    self.mem.ledger.sent.remove(&key);
                }
                // the ledger's rule: pending never again; applied after a game week or on a new
                // cause; a never-run order again after a day; another refusal on a new cause
                if !self.mem.ledger.may_send(&key, &why, hour, 7 * DAY) {
                    continue;
                }
                let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                self.mem.ledger.sent.insert(
                    key,
                    control::Sent {
                        hour,
                        cause: why.clone(),
                        state: control::SentState::Pending,
                        order_id: id.clone(),
                    },
                );
                rep.records.push(json!({"kind": "command_structure", "hour": hour, "chosen": tool, "args": args, "reason": why}));
                // the group goes before any other order on its armies in the hour (the core keeps
                // the higher value when two orders name one army)
                let value = if tool == "hoi4_army_group_create" {
                    5.0
                } else {
                    1.0
                };
                // the structure that forms the group is the war path's; at war only its group
                // and joins (never reshaped at war)
                if !at_war_now || tool == "hoi4_army_group_create" {
                    rep.war_path.insert(id.clone());
                }
                rep.orders.push(Order {
                    id,
                    lane: control::LANE,
                    tool: tool.into(),
                    args,
                    objects: vec![],
                    cause: why,
                    value,
                    expect: None,
                    undoes: vec!["split".into()],
                });
            }
        }
        // the operations' lines: a front on the enemy's border, then the offensive line into the
        // objective (the plan is executed by the control step once the lines stand); an army the
        // structure reshapes this hour (merged, spilling over its limit) gets its line next hour
        let reshaped: BTreeSet<String> = rep
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_army_merge" || o.tool == "hoi4_army_detach")
            .flat_map(|o| {
                ["army", "source", "target", "into"].map(|k| o.args[k].as_str().map(str::to_string))
            })
            .flatten()
            .collect();
        // THE GROUP IS PART OF THE OPERATION: at war in an active land operation with no army
        // group to fight it, a game day is a fault row naming what the structure waits for
        let at_war_op = self.mem.ops.iter().any(|o| {
            o.owns()
                && o.kind == super::ops::Kind::Land
                && o.enemies.iter().any(|e| w.enemies.contains(e))
        });
        if at_war_op && gp.is_empty() {
            // whole game days without a group, each written once in the first read that shows it
            // (never by an hour multiple: a read may skip that hour)
            let since = *self.mem.ungrouped_since.get_or_insert(hour);
            let days = (hour - since).div_euclid(DAY);
            if days >= 1
                && self
                    .mem
                    .ledger
                    .gate
                    .get("structure_not_formed")
                    .is_none_or(|d| d.0 != days)
            {
                self.mem
                    .ledger
                    .gate
                    .insert("structure_not_formed".into(), (days, 0, 0));
                let waits: Vec<String> = self
                    .mem
                    .ledger
                    .sent
                    .iter()
                    .filter(|(k, _)| {
                        k.ends_with("|group")
                            || k.contains("|join|")
                            || k.contains("|merge|")
                            || k.contains("|spill|")
                    })
                    .map(|(k, sv)| format!("{k}: {:?} at {}", sv.state, sv.hour))
                    .collect();
                rep.records.push(json!({"kind": "fault", "fault": "structure_not_formed", "code": "structure_not_formed", "hour": hour, "since": since,
                    "groups": w.groups.iter().map(|g| (g.name.clone(), g.armies.len())).collect::<Vec<_>>(),
                    "structure_orders": waits, "unsettled": unsettled,
                    "reason": "at war in a land operation with no army group on its border for a game day: the structure orders and what they wait for"}));
            }
            // THE FAULT HAS A RESPONDER (a live campaign: raised 334 times, answered never; the
            // group order stood refused from before the war): once the fault is as old as the
            // structure's rebuild days (the plan's `units.structure_rebuild_days`; else two of
            // the structure's daily passes: one to send, one to re-send a refused order) the
            // structure's sent orders are forgotten and it is decided again from this read's fronts
            let rebuild = plan["units"]["structure_rebuild_days"]
                .as_i64()
                .filter(|d| *d > 0)
                .unwrap_or(2);
            if days >= rebuild
                && self
                    .mem
                    .structure_rebuilt
                    .is_none_or(|r| hour - r >= rebuild * DAY)
            {
                let dropped: Vec<String> = self
                    .mem
                    .ledger
                    .sent
                    .keys()
                    .filter(|k| {
                        k.ends_with("|group")
                            || k.contains("|join|")
                            || k.contains("|merge|")
                            || k.contains("|spill|")
                    })
                    .cloned()
                    .collect();
                self.mem.ledger.sent.retain(|k, _| !dropped.contains(k));
                self.mem.structure_day = None;
                self.mem.structure_armies.clear();
                self.mem.structure_rebuilt = Some(hour);
                rep.records.push(json!({"kind": "structure_rebuilt", "hour": hour, "since": since, "days": days, "rebuild_days": rebuild,
                    "forgotten": dropped, "fronts": m.segments.iter().filter(|s| s.relation == super::front::Relation::War).map(|s| s.key.clone()).collect::<Vec<_>>(),
                    "reason": "structure_not_formed stood its rebuild days: the structure orders are forgotten and the structure is decided again from the current fronts"}));
            }
        } else {
            self.mem.ungrouped_since = None;
            self.mem.ledger.gate.remove("structure_not_formed");
        }
        let (go, gr) = super::lines::simple_war(&gp, &w, &mut self.mem.ledger, hour);
        rep.war_path.extend(go.iter().map(|o| o.id.clone()));
        rep.orders.extend(go);
        rep.records.extend(gr);
        // the per-army form has the same daily attack read and faults (executing without battle,
        // pace short): an operation at war with no group is judged on its own armies
        if gp.is_empty() {
            for op in self.mem.ops.iter().filter(|o| {
                o.owns()
                    && o.kind == super::ops::Kind::Land
                    && o.enemies.iter().any(|e| w.enemies.contains(e))
            }) {
                let names: BTreeSet<String> = op
                    .armies()
                    .into_iter()
                    .filter(|a| {
                        w.army_index
                            .get(a)
                            .is_some_and(|i| !w.armies[*i].divs.is_empty())
                    })
                    .collect();
                if names.is_empty() {
                    continue;
                }
                let border: BTreeSet<u32> = m
                    .segments
                    .iter()
                    .filter(|g| op.enemies.contains(&g.tag))
                    .map(|g| g.own_state)
                    .collect();
                let pp = super::lines::GroupPlan {
                    op: op.id.clone(),
                    group: format!("armies of {}", op.id),
                    enemies: op.enemies.clone(),
                    armies: names.clone(),
                    border,
                    objective: None,
                    ahead: false,
                    covers: Vec::new(),
                    execute_ahead: None,
                    deadline: Some(
                        op.attack_start.unwrap_or(op.started)
                            + op.deadline_days
                                .unwrap_or(super::assess::AssessParams::default().deadline_days)
                                * DAY,
                    ),
                };
                let armies: Vec<&super::world::Army> = names
                    .iter()
                    .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                    .collect();
                let executing = armies.iter().any(|a| a.executing);
                super::lines::attack_read(
                    &pp,
                    &w,
                    &mut self.mem.ledger,
                    hour,
                    &[],
                    &armies,
                    executing,
                    &mut rep.records,
                );
            }
        }
        // the operations running and the work this lane holds open, for the core's speed writer:
        // its fault rows this hour, an execute gate waiting, own states the enemy holds
        let lost = w
            .states
            .values()
            .filter(|s| s.owner.is_some() && s.owner == w.player && !w.is_own(s.id))
            .count();
        let faults = rep.records.iter().filter(|r| r["kind"] == "fault").count();
        let gates = rep
            .records
            .iter()
            .filter(|r| r["kind"] == "execute_gate")
            .count();
        // what the closing arms need from the supply side this hour (`arm_supply_need`, ops.rs
        // mobile_aim): the supply lane reads them as starving-army inputs
        let arm_needs: Vec<&Value> = rep
            .records
            .iter()
            .filter(|r| r["kind"] == "arm_supply_need")
            .collect();
        rep.writes.push(("units:operation".to_string(), json!({"hour": hour, "ops": ops_now, "arm_needs": arm_needs,
            "open": faults + gates + lost, "faults": faults, "gates": gates, "own_states_lost": lost})));
        // (an army of a group whose plan stands draws no line of its own: skipped like one reshaped)
        // (taken again after the group orders of this hour: a group front sent this hour stands)
        self.mem.attacking_armies = self.attacking_armies(&w);
        let gfacts = self.group_facts(pic);
        // (a group's mobile army on the main axis draws its own line beside the group's plan)
        let planned_now: BTreeSet<String> = gfacts
            .group_of
            .iter()
            .filter(|(a, g)| gfacts.planned.contains(*g) && !self.mem.mobile_armies.contains(*a))
            .map(|(a, _)| a.clone())
            .collect();
        let mut skip: BTreeSet<String> = reshaped.union(&planned_now).cloned().collect();
        // A STRETCH'S HOLDER ATTACKS WHEN ITS OWN ODDS SAY SO (live beds: a 24-division holder cut
        // off from the main border held its front for eight days or the whole war while the group
        // attacked beside it): at war with the stretch's enemy, its stretch front read back, and
        // the attack odds against what its best segment is expected to meet at the plan's attack
        // confidence, it fights by its own front, offensive and execute as an attacker outside
        // the group plans does; else it holds (its front only)
        let mut parts: BTreeMap<String, String> = BTreeMap::new();
        for st in &stretches {
            let Some(a) = &st.army else { continue };
            let Some(army) = w.army_index.get(a).map(|i| &w.armies[*i]) else {
                continue;
            };
            let fronted = stretch_fronted(army, st, &self.mem.ledger);
            let best = m
                .segments
                .iter()
                .filter(|g| {
                    g.relation == super::front::Relation::War
                        && st.enemies.contains(&g.tag)
                        && st.states.contains(&g.own_state)
                })
                .map(|g| g.attack_mean.p)
                .fold(None, |b: Option<f64>, p| Some(b.map_or(p, |b| b.max(p))));
            let attacks = fronted && best.is_some_and(|p| p >= fp.attack_confidence);
            if let Some(p) = best.filter(|_| fronted) {
                if self.mem.stretch_rows.insert(format!(
                    "{}|attacks|{a}|{attacks}|{}",
                    st.op,
                    hour.div_euclid(DAY)
                )) {
                    rep.records.push(json!({"kind": "stretch_attack", "operation": st.op, "hour": hour, "army": a, "states": st.states,
                        "chosen": if attacks { "attack" } else { "hold" }, "attack_p": p, "confidence": fp.attack_confidence,
                        "reason": if attacks { "the holder's best segment is attacked at the plan's confidence: it attacks along its own axis" } else { "below the plan's attack confidence on every segment of the stretch: it holds" }}));
                }
            }
            // THE PART'S SURPLUS IS ITS SECOND AXIS ([`super::stretch::part_attack`]): the holder
            // keeps the hold need and holds by its stretch front; the divisions above the need
            // go to the part's own attacking army (drawn by the lines as an attacker of the
            // operation), when the odds and the part's supply carry an attack
            let min_supply = self
                .mem
                .ops
                .iter()
                .find(|o| o.id == st.op)
                .map_or(super::ops::OpParams::default().min_supply, |o| {
                    o.params.min_supply
                });
            let hold_now = super::stretch::hold_need(&m, st);
            // A NEED THAT DIPS FOR A DAY FREES NOTHING (a war bed: 14, 7 for a day, 14 again; the
            // 8 detached on the dip never came back): the part's hold is the largest need read in
            // the last game day
            let seen = self
                .mem
                .part_need
                .entry(format!("{}|{:?}", st.op, st.states))
                .or_default();
            seen.insert(hour, hold_now);
            seen.retain(|h, _| *h + DAY > hour);
            let hold = seen.values().copied().max().unwrap_or(hold_now);
            // only at war with the part's enemy (before it, the hold need of no war segment is 0)
            let at_war_here = m.segments.iter().any(|g| {
                g.relation == super::front::Relation::War
                    && st.enemies.contains(&g.tag)
                    && st.states.contains(&g.own_state)
            });
            let pa = if fronted && at_war_here {
                super::stretch::part_attack(
                    &w,
                    st,
                    hold,
                    best,
                    fp.attack_confidence,
                    min_supply,
                    &self.mem.ports,
                    hour,
                )
            } else {
                None
            };
            if let Some(pa) = pa {
                let key = format!("army:{a}|part_attack");
                let cause = format!(
                    "{}:part_attack:{:?}:{}",
                    st.op,
                    st.states,
                    pa.detach.join(",")
                );
                if self.mem.stretch_rows.insert(format!(
                    "{}|part|{a}|{}|{}|{}",
                    st.op,
                    pa.chosen,
                    pa.detach.len(),
                    hour.div_euclid(DAY)
                )) {
                    rep.records.push(pa.row.clone());
                }
                // the detach answered applied while the same divisions still stand in the holder: its
                // effect is not read (the condition did not clear): a fault row names it, once a day,
                // and the detach goes again a game day after it was applied
                let stale = self
                    .mem
                    .ledger
                    .sent
                    .get(&key)
                    .filter(|s| {
                        matches!(s.state, control::SentState::Applied)
                            && s.cause == cause
                            && hour > s.hour
                    })
                    .map(|s| s.hour);
                if let Some(at) = stale.filter(|_| !pa.detach.is_empty()) {
                    if self.mem.stretch_rows.insert(format!(
                        "{}|part_detach_stale|{a}|{}",
                        st.op,
                        hour.div_euclid(DAY)
                    )) {
                        rep.records.push(json!({"kind": "fault", "fault": "part_detach_not_effective", "code": "part_detach_not_effective", "army": a, "operation": st.op,
                            "hour": hour, "applied_hour": at, "divisions": pa.detach, "states": st.states,
                            "reason": "the part's surplus detach was answered applied, but the same divisions still stand in the holder: it goes again a game day after"}));
                    }
                }
                if !pa.detach.is_empty() && self.mem.ledger.may_send(&key, &cause, hour, DAY) {
                    let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                    self.mem.ledger.sent.insert(
                        key,
                        control::Sent {
                            hour,
                            cause: cause.clone(),
                            state: control::SentState::Pending,
                            order_id: id.clone(),
                        },
                    );
                    let mut args = json!({"army": a, "divisions": pa.detach});
                    if let Some(into) = &pa.attacker {
                        args["into"] = json!(into);
                    }
                    rep.war_path.insert(id.clone());
                    rep.orders.push(Order {
                        id,
                        lane: control::LANE,
                        tool: "hoi4_army_detach".into(),
                        args,
                        objects: vec![format!("army:{a}")],
                        cause,
                        value: 5.0,
                        expect: None,
                        undoes: vec![],
                    });
                }
                // the hold comes back first: the attacker's divisions standing in the part go back
                // into the holder (one order a day for an unchanged cause; refused, re-decided on
                // the next read with the new picture)
                if let (false, Some(att)) = (pa.recall.is_empty(), &pa.attacker) {
                    let rkey = format!("army:{att}|part_recall");
                    let rcause = format!(
                        "{}:part_recall:{:?}:{}",
                        st.op,
                        st.states,
                        pa.recall.join(",")
                    );
                    if self.mem.ledger.may_send(&rkey, &rcause, hour, DAY) {
                        let id = format!("u:{hour}:{:016x}", control::fxhash(&rkey));
                        self.mem.ledger.sent.insert(
                            rkey,
                            control::Sent {
                                hour,
                                cause: rcause.clone(),
                                state: control::SentState::Pending,
                                order_id: id.clone(),
                            },
                        );
                        rep.war_path.insert(id.clone());
                        rep.orders.push(Order {
                            id,
                            lane: control::LANE,
                            tool: "hoi4_army_detach".into(),
                            args: json!({"army": att, "divisions": pa.recall, "into": a}),
                            objects: vec![format!("army:{att}"), format!("army:{a}")],
                            cause: rcause,
                            value: 5.0,
                            expect: None,
                            undoes: vec![],
                        });
                    }
                }
                // the holder never attacks with the hold; the attacker holds while the odds or
                // the supply say no
                skip.insert(a.clone());
                if let Some(att) = &pa.attacker {
                    if !attacks || pa.row["supply"].as_f64().is_none_or(|s| s < min_supply) {
                        skip.insert(att.clone());
                    } else {
                        parts.insert(att.clone(), a.clone());
                    }
                }
                continue;
            }
            if !attacks {
                skip.insert(a.clone());
            }
        }
        // each stretch's holding army: its own front there, once (read back by its front order)
        for st in &stretches {
            let Some(a) = &st.army else { continue };
            let Some(army) = w.army_index.get(a).map(|i| &w.armies[*i]) else {
                continue;
            };
            // a front over part of the stretch is drawn again over all of it (a one-province front
            // left the rest unlined and the holder idle)
            // A HOLDER WITH IDLE DIVISIONS DRAWS ITS FRONT AGAIN (a replayed war: the holder, which
            // never attacks with the hold, kept a front read over the stretch while six of its
            // divisions stood on no front for days): a division of the holder on no plan order
            // (none read, or no order's division list of its army names it), not marching and
            // not in battle puts the front over the stretch again, a game day after the last one
            // (on no order of the army as read: no order's division list names it)
            let on_order: BTreeSet<&str> = army
                .orders
                .iter()
                .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
                .flat_map(|o| o.division_ids.iter().map(String::as_str))
                .collect();
            let listed = army.orders.iter().any(|o| {
                !o.division_ids.is_empty() || o.children.iter().any(|c| !c.division_ids.is_empty())
            });
            let idle = army
                .divs
                .iter()
                .map(|i| &w.divs[*i])
                .filter(|d| {
                    (d.plan_order.is_none() || listed && !on_order.contains(d.id.as_str()))
                        && d.heading.is_none()
                        && !d.in_combat
                })
                .count();
            // A FALLBACK SENT TO THE HOLDER AFTER ITS STRETCH FRONT ENDS THAT FRONT'S TASK (a
            // replayed war: a fallback line the day after the front left the holder's divisions on
            // no order of its own for two weeks): the stretch front goes again after it, its cause
            // naming the fallback's hour
            let front_sent = self
                .mem
                .ledger
                .sent
                .get(&format!("army:{a}|stretch_front"))
                .map(|s| (s.hour, s.cause.clone()));
            let fell = self
                .mem
                .ledger
                .sent
                .get(&format!("army:{a}|fallback"))
                .filter(|f| {
                    f.state == control::SentState::Applied
                        && front_sent.as_ref().is_some_and(|(h, c)| {
                            f.hour >= *h && !c.ends_with(&format!("|after_fallback:{}", f.hour))
                        })
                })
                .map(|f| f.hour);
            if stretch_fronted(army, st, &self.mem.ledger) && idle == 0 && fell.is_none() {
                continue;
            }
            // A REDRAW KEEPS ITS DIVISIONS: THE IDLE JOIN THE FRONT THAT STANDS (a war bed: the
            // cut-off holder's front went again every day for three weeks, 36 orders grew to 60,
            // each new order got none of the divisions and the second state of the part emptied):
            // with the front over the stretch standing and no fallback after it, the divisions on
            // no order are assigned to that front; the front is drawn again only when the
            // stretch's states changed (no front over them) or a fallback ended it
            if stretch_fronted(army, st, &self.mem.ledger) && fell.is_none() {
                // the front order furthest below its states' need (the game may split the front
                // per state: the emptier state's order takes them)
                let lack = |o: &super::world::PlanOrder| {
                    let need: usize = st
                        .states
                        .iter()
                        .filter(|s| o.states.contains(s))
                        .map(|s| st.need_by_state.get(s).copied().unwrap_or(0))
                        .sum();
                    need as i64 - o.division_ids.len().max(o.divisions as usize) as i64
                };
                let order = army
                    .orders
                    .iter()
                    .filter(|o| {
                        o.kind == "front"
                            && o.id > 0
                            && o.states.iter().any(|s| st.states.contains(s))
                    })
                    .max_by_key(|o| (lack(o), o.id))
                    .map(|o| o.id);
                let mut idle_ids: Vec<String> = army
                    .divs
                    .iter()
                    .map(|i| &w.divs[*i])
                    .filter(|d| {
                        (d.plan_order.is_none() || listed && !on_order.contains(d.id.as_str()))
                            && d.heading.is_none()
                            && !d.in_combat
                    })
                    .map(|d| d.id.clone())
                    .collect();
                idle_ids.sort();
                // (the front's order id not read: drawn again below, named by its row)
                if let Some(o) = order {
                    let key = format!("army:{a}|stretch_assign");
                    let cause = format!("{}|stretch_assign:{o}:{}", st.op, idle_ids.join(","));
                    if self.mem.ledger.may_send(&key, &cause, hour, DAY) {
                        let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
                        self.mem.ledger.sent.insert(
                            key,
                            control::Sent {
                                hour,
                                cause: cause.clone(),
                                state: control::SentState::Pending,
                                order_id: id.clone(),
                            },
                        );
                        let args =
                            json!({"army": a, "assign": {"order": o, "divisions": idle_ids}});
                        rep.records.push(json!({"kind": "battle_line", "operation": st.op, "hour": hour, "chosen": "assign_to_stretch_front", "args": args, "stretch": true, "idle_divisions": idle,
                            "reason": "the holder's front over the stretch stands: its divisions on no order join it (no new front)"}));
                        rep.war_path.insert(id.clone());
                        rep.orders.push(Order {
                            id,
                            lane: control::LANE,
                            tool: "hoi4_army_plan".into(),
                            args,
                            objects: vec![format!("army:{a}")],
                            cause,
                            value: 3.0,
                            expect: None,
                            undoes: vec![],
                        });
                    }
                    continue;
                }
            }
            // its front covers every state of the stretch
            let front: Vec<u32> = sized.get(a).map_or_else(
                || st.states.iter().copied().collect(),
                |z| z.front_states.clone(),
            );
            let key = format!("army:{a}|stretch_front");
            let cause = match fell {
                Some(h) => format!("{}|after_fallback:{h}", stretch_front_cause(st, &front)),
                None => stretch_front_cause(st, &front),
            };
            if !self.mem.ledger.may_send_after(&key, &cause, hour, DAY) {
                continue;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            self.mem.ledger.sent.insert(
                key,
                control::Sent {
                    hour,
                    cause: cause.clone(),
                    state: control::SentState::Pending,
                    order_id: id.clone(),
                },
            );
            let against: Value = if st.enemies.len() == 1 {
                json!(st.enemies[0])
            } else {
                json!(st.enemies)
            };
            let args = json!({"army": a, "against": against, "own_states": front});
            rep.records.push(json!({"kind": "battle_line", "operation": st.op, "hour": hour, "chosen": "hoi4_army_front", "args": args, "stretch": true, "idle_divisions": idle, "reason": st.why}));
            rep.war_path.insert(id.clone());
            rep.orders.push(Order {
                id,
                lane: control::LANE,
                tool: "hoi4_army_front".into(),
                args,
                objects: vec![format!("army:{a}")],
                cause,
                value: 3.0,
                expect: None,
                undoes: vec![],
            });
        }
        let (lo, lr) = super::lines::draw_assessed(
            &self.mem.ops,
            &w,
            &m,
            &mut self.mem.ledger,
            hour,
            super::lines::Assessed {
                da: super::lines::DrawArmies {
                    reshaped: &skip,
                    mobile: &self.mem.mobile_armies,
                    parts: &parts,
                },
                plans: &gp,
                alloc: self.mem.alloc.as_ref(),
                rules: &self.rules,
                shapes: &alloc::ShapeParams::from_plan(plan),
            },
        );
        rep.orders.extend(lo);
        rep.records.extend(lr);
        // a group on a border at war that no plan and no line above took holds that border
        let (to, tr) = group_tasks(&w, &m, &gp, &cover, &mut self.mem.ledger, hour, &rep.orders);
        rep.war_path.extend(to.iter().map(|o| o.id.clone()));
        rep.orders.extend(to);
        rep.records.extend(tr);
        // every other army stands on its line: a share of a border no war line takes (at peace
        // too: the start line of a planned attack, a hold), else depth for a stack past supply
        let named: BTreeSet<String> = rep
            .orders
            .iter()
            .flat_map(|o| o.objects.iter())
            .filter_map(|x| x.strip_prefix("army:"))
            .map(str::to_string)
            .chain(skip.iter().cloned())
            .collect();
        let (so, sr) = super::spread::lines_everywhere(&w, &m, &mut self.mem.ledger, hour, &named);
        rep.war_path.extend(so.iter().map(|o| o.id.clone()));
        rep.orders.extend(so);
        rep.records.extend(sr);
        // sea operations: draw in Prepare, launch at the attack, then build up
        for op in self
            .mem
            .ops
            .iter()
            .filter(|o| o.kind == Kind::Sea && o.owns())
        {
            let Some(sea) = self.mem.sea.get_mut(&op.id) else {
                continue;
            };
            if let Err(missing) = offered("sea_landing", &caps) {
                rep.records.push(json!({"kind": "sea_landing", "operation": op.id, "hour": hour, "chosen": "hold",
                    "reason": "capabilities not proven", "missing": missing}));
                continue;
            }
            let (drawn, launched) = (sea.drawn, sea.launched);
            let (o, why) = sea.orders(&op.id, &w, inv, &tp, op.phase >= Phase::Breakthrough, hour);
            if sea.drawn != drawn || sea.launched != launched {
                rep.records.push(json!({"kind": "sea_landing", "operation": op.id, "hour": hour,
                    "chosen": if sea.launched { "launch" } else { "draw" }, "reason": why.unwrap_or_else(|| "air gate and the game's invasion test open".into()),
                    "value": {"air": sea.air_share, "orders": o.len()}, "assumptions": {"air_gate": tp.air_gate, "prep_days": sea.prep_days, "gates_read": inv.is_some()}}));
            }
            rep.orders.extend(o);
        }
        // fallback lines behind weak war segments, and divisions outside every army: once per cause
        // the ledger decides (pending never again; applied after a game week; never ran after a day)
        let settle = 7 * DAY;
        let once = |rep: &mut HourReport,
                    ledger: &mut Ledger,
                    key: String,
                    cause: String,
                    tool: &str,
                    args: Value,
                    objects: Vec<String>,
                    settle: GameHour| {
            if !ledger.may_send(&key, &cause, hour, settle) {
                return;
            }
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key,
                control::Sent {
                    hour,
                    cause: cause.clone(),
                    state: control::SentState::Pending,
                    order_id: id.clone(),
                },
            );
            rep.records
                .push(json!({"kind": tool, "hour": hour, "chosen": args, "reason": cause}));
            rep.orders.push(Order {
                id,
                lane: control::LANE,
                tool: tool.into(),
                args,
                objects,
                cause,
                value: 2.5,
                expect: None,
                undoes: vec![],
            });
        };
        if offered("fallback", &caps).is_ok() {
            for (army, states, cause) in theatre::fallback_lines(
                &w,
                &m,
                &self.mem.front_plan,
                fp.hold_confidence,
                &self
                    .mem
                    .alloc
                    .as_ref()
                    .map(|a| a.front.clone())
                    .unwrap_or_default(),
            ) {
                // the defence mans this line (its army is its group's, the guard refuses it)
                if fallback_by_defence.contains(&army) {
                    continue;
                }
                // (the game refuses a battle plan for an army without a commander: 39 of 138
                // fallback lines on six beds answered no_commander; the line waits for one)
                if !w
                    .army_index
                    .get(&army)
                    .is_some_and(|i| w.armies[*i].commander.is_some())
                {
                    continue;
                }
                once(
                    &mut rep,
                    &mut self.mem.ledger,
                    format!("army:{army}|fallback"),
                    cause,
                    "hoi4_army_fallback",
                    json!({"army": army, "states": states}),
                    vec![format!("army:{army}")],
                    settle,
                );
            }
        }
        if offered("assign", &caps).is_ok() {
            // divisions outside every army: where an army stands in the state they are folded
            // into it; where none does, an army is created only while the layout lacks one
            // (super::layout: armies by the divisions they lead, a few a game day, the biggest
            // stacks first; the game's own alert names hoi4_army_create; a start may have no army)
            let lp = super::layout::LayoutParams::from_plan(plan);
            let shown = |s: &super::world::StateId| {
                w.armies
                    .iter()
                    .any(|a| a.states.contains_key(s) && !a.divs.is_empty())
            };
            self.mem
                .creates
                .retain(|(h, _)| hour - *h < DAY.max(lp.recreate_hours()));
            let today = self
                .mem
                .creates
                .iter()
                .filter(|(h, _)| hour - *h < DAY)
                .count();
            let unsettled = self
                .mem
                .creates
                .iter()
                .filter(|(h, s)| hour - *h < DAY && !shown(s))
                .count();
            // by border side: a division on the cover never joins the attack's army (structure_sides)
            let sides = self.structure_sides(plan, &w, &m);
            // a state the defence could not man while divisions of no army stand next to it: its
            // fold is not held to the day's creation limit (super::defend::Answer::fold_now)
            let mut folds = super::layout::unassigned_sided(&w, &lp, unsettled, today, &sides);
            if !fold_now.is_empty() {
                let urgent = super::layout::unassigned_sided(&w, &lp, 0, 0, &sides);
                for f in folds.iter_mut() {
                    if let super::layout::Fold::Wait(state, why) = f {
                        if let Some(u) = urgent.iter().find(|u| matches!(u, super::layout::Fold::Create(x) | super::layout::Fold::Join(x, _) | super::layout::Fold::Assign(x) if *x == *state && fold_now.contains(x))) {
                            rep.records.push(json!({"kind": "army_layout", "hour": hour, "chosen": "fold_now", "state": *state, "waited": why.clone(),
                                "reason": "the defence's answer is short next to these divisions of no army: folded now, past the day's creation limit"}));
                            *f = u.clone();
                        }
                    }
                }
            }
            // THE FOLD'S CAUSE NAMES THE DIVISIONS IT FOLDS (a recorded western war: an assign of
            // the training state's divisions read applied, newly trained ones stood there without an
            // army and the same cause waited the ledger's week: no_idle_division 34 times): other
            // divisions of no army in the state are a new cause and are folded at once; the same
            // divisions still of no army a game day after an applied fold are folded again (the
            // verdict read the call, the armies read shows whether it took)
            let waiting = |state: super::world::StateId| {
                use std::hash::{Hash, Hasher};
                let mut ids: Vec<&str> = w
                    .unassigned
                    .iter()
                    .filter(|i| w.divs[**i].state == Some(state))
                    .map(|i| w.divs[*i].id.as_str())
                    .collect();
                ids.sort_unstable();
                let mut h = std::collections::hash_map::DefaultHasher::new();
                ids.hash(&mut h);
                format!("{}d{:x}", ids.len(), h.finish() & 0xffff_ffff)
            };
            for fold in folds {
                match fold {
                    super::layout::Fold::Assign(state) => once(
                        &mut rep,
                        &mut self.mem.ledger,
                        format!("state:{state}|unassigned"),
                        format!("unassigned:{state}:{}", waiting(state)),
                        "hoi4_army_assign",
                        json!({"state_id": state}),
                        vec![format!("state:{state}")],
                        DAY,
                    ),
                    super::layout::Fold::Join(state, army) => once(
                        &mut rep,
                        &mut self.mem.ledger,
                        format!("state:{state}|unassigned"),
                        format!("unassigned:{state}:{army}:{}", waiting(state)),
                        "hoi4_army_assign",
                        json!({"state_id": state, "army": army}),
                        vec![format!("state:{state}"), format!("army:{army}")],
                        DAY,
                    ),
                    super::layout::Fold::Create(state) => {
                        let key = format!("state:{state}|unassigned");
                        if self.mem.ledger.may_send(
                            &key,
                            &format!("unassigned:{state}"),
                            hour,
                            lp.recreate_hours(),
                        ) {
                            self.mem.creates.push((hour, state));
                        }
                        once(
                            &mut rep,
                            &mut self.mem.ledger,
                            key,
                            format!("unassigned:{state}"),
                            "hoi4_army_create",
                            json!({"state_id": state}),
                            vec![format!("state:{state}")],
                            lp.recreate_hours(),
                        );
                    }
                    super::layout::Fold::Wait(state, why) => {
                        if self.mem.layout_waits.insert(state) {
                            rep.records.push(json!({"kind": "army_layout", "hour": hour, "chosen": "wait", "state": state, "reason": why}));
                        }
                    }
                }
            }
        }
        let t_end = t0.elapsed().as_secs_f64() * 1e3;
        rep.ms.insert("world", t_world);
        rep.ms.insert("front", t_front - t_world);
        rep.ms.insert("ops", t_ops - t_front);
        rep.ms.insert("alloc", t_alloc - t_ops);
        rep.ms.insert("control", t_control - t_alloc);
        rep.ms.insert("total", t_end);
        rep.json = json!({"hour": hour, "world": w.summary(), "segments": m.segments.len(),
            "coverage_missing": m.missing(&[]), "alloc": a.json(), "rerun": rerun,
            "ops": self.mem.ops.iter().map(Operation::json).collect::<Vec<_>>(),
            "control": c.counts(), "orders": rep.orders.len(), "records": rep.records.len(), "suppressed": self.mem.ledger.suppressed,
            "ms": rep.ms});
        rep
    }
}

/// The side value's evidence, once an hour after the front model is built: a battle first seen
/// is booked with its enemy and our win chance as the segment's odds say then (we attack: the
/// attack against the expected enemy; we defend: the hold); a booked battle gone from a battles
/// read has ended, at the side winning when last read.
fn side_book(mem: &mut UnitsMemory, w: &super::world::World, m: &FrontModel) {
    if !w.battles_read {
        return;
    }
    let now: BTreeSet<i64> = w.battles.iter().map(|b| b.id).collect();
    let ended: Vec<i64> = mem
        .battle_book
        .keys()
        .filter(|id| !now.contains(id))
        .copied()
        .collect();
    for id in ended {
        if let Some((tag, p, Some(won))) = mem.battle_book.remove(&id) {
            mem.side_ended.entry(tag).or_default().push((won, p));
        }
    }
    for b in &w.battles {
        if let Some(e) = mem.battle_book.get_mut(&b.id) {
            e.2 = b.we_win.or(e.2);
            continue;
        }
        let Some(st) = b.state else { continue };
        let seg = if b.we_attack {
            m.segments.iter().find(|s| s.enemy_states.contains(&st))
        } else {
            m.segments.iter().find(|s| s.own_state == st)
        };
        let Some(s) = seg.filter(|s| w.enemies.contains(&s.tag)) else {
            continue;
        };
        let p = if b.we_attack {
            s.attack_mean.p
        } else {
            s.defend.p
        };
        mem.battle_book.insert(b.id, (s.tag.clone(), p, b.we_win));
    }
}

/// What becomes of a division's order beside the stretches cut off from the main border: None =
/// it goes; else the row's kind. `kept` the division stands on a stretch or belongs to a holder,
/// `holder` it belongs to one, `here`/`target` the stretch it stands on / is ordered into.
/// `attack_out`: the order takes it from its stretch into a state the enemy holds for its
/// operation, with the divisions the stretch may still give above its hold need (`Some(None)`:
/// the need is UNKNOWN).
fn stretch_order(
    kept: bool,
    holder: bool,
    here: Option<usize>,
    target: Option<usize>,
    cause: &str,
    attack_out: Option<Option<usize>>,
) -> Option<&'static str> {
    let inside = here.is_some() && here == target;
    match attack_out {
        Some(Some(n)) if n > 0 => return None,
        Some(Some(_)) => return Some("stretch_kept_need"),
        Some(None) => return Some("stretch_kept_need_unknown"),
        None => {}
    }
    match (kept, target) {
        (true, _)
            if inside
                && cause.starts_with("defend:")
                && (!holder || cause.starts_with("defend:retake:")) =>
        {
            None
        }
        (true, _) => Some("stretch_kept"),
        (false, Some(_)) => Some("stretch_unreachable"),
        (false, None) => None,
    }
}

/// The allocation's settle time in a declaration's lead: it re-runs at least once a game day, so a
/// division it re-tasks is ordered at most this long after the need appears.
const ALLOC_SETTLE: GameHour = DAY;

/// The divisions a cut-off stretch keeps, each with its stretch's states: those standing in a
/// stretch held apart, and the divisions of a stretch's holder army.
fn stretch_map(
    w: &World,
    apart: &[(String, BTreeSet<super::world::StateId>)],
    stretches: &[super::stretch::Stretch],
) -> BTreeMap<String, BTreeSet<super::world::StateId>> {
    let mut out = BTreeMap::new();
    for d in &w.divs {
        let st = d
            .state
            .and_then(|x| {
                apart
                    .iter()
                    .find(|(_, st)| st.contains(&x))
                    .map(|(_, st)| st.clone())
            })
            .or_else(|| {
                d.army
                    .as_ref()
                    .and_then(|a| stretches.iter().find(|x| x.army.as_ref() == Some(a)))
                    .map(|x| x.states.clone())
            });
        if let Some(st) = st {
            out.insert(d.id.clone(), st);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::synth;

    /// The side value both ways from this war's ended battles, each at the prediction made when
    /// it began: lost attacks raise the foe's value (our odds fall), won ones lower it; a battle
    /// still running moves nothing
    /// Inside its own cut-off stretch a division defends; nobody is taken out of it, nobody is
    /// sent in across land that is not ours, and each dropped order names its row.
    #[test]
    fn a_stretch_is_defended_from_inside_and_every_dropped_order_has_a_row() {
        use super::stretch_order;
        let (here, other) = (Some(0), Some(1));
        assert_eq!(
            stretch_order(true, false, here, here, "defend:guard:7", None),
            None,
            "a division standing there answers"
        );
        assert_eq!(
            stretch_order(true, true, here, here, "defend:retake:7", None),
            None,
            "the holder retakes a lost state of its own stretch"
        );
        assert_eq!(
            stretch_order(true, true, here, here, "defend:guard:7", None),
            Some("stretch_kept"),
            "the holder's front mans the rest"
        );
        assert_eq!(
            stretch_order(true, false, here, None, "defend:guard:7", None),
            Some("stretch_kept")
        );
        assert_eq!(
            stretch_order(true, false, here, other, "defend:retake:7", None),
            Some("stretch_kept")
        );
        assert_eq!(
            stretch_order(true, false, here, here, "op:close:7", None),
            Some("stretch_kept")
        );
        assert_eq!(
            stretch_order(false, false, None, here, "defend:guard:7", None),
            Some("stretch_unreachable")
        );
        assert_eq!(
            stretch_order(false, false, None, None, "defend:guard:7", None),
            None,
            "orders elsewhere are untouched"
        );
        // ATTACKING OUT OF IT (a war bed: 363 closing-arm decisions out of the exclave dropped):
        // the operation takes what stands above the stretch's hold need, nothing below it, and
        // nothing on an unknown need
        assert_eq!(
            stretch_order(
                true,
                true,
                here,
                None,
                "computed:POL:close:762",
                Some(Some(3))
            ),
            None,
            "above the need the attack goes"
        );
        assert_eq!(
            stretch_order(
                true,
                false,
                here,
                None,
                "computed:POL:exploit:762",
                Some(Some(0))
            ),
            Some("stretch_kept_need")
        );
        assert_eq!(
            stretch_order(true, true, here, None, "computed:POL:close:762", Some(None)),
            Some("stretch_kept_need_unknown")
        );
    }

    #[test]
    fn the_side_value_follows_this_wars_ended_battles_at_their_own_predictions() {
        use crate::exec_units::odds::{
            side_prior, side_value_by_battles, GroundRules, SIDE_PRIOR_WEIGHT,
        };
        use crate::exec_units::world::Battle;
        let mut w = synth::line(4, 48, 3.0);
        let m = FrontModel::build(
            &w,
            &crate::exec_units::world::TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        );
        let s = &m.segments[0];
        let (tag, enemy_state) = (s.tag.clone(), s.enemy_states[0]);
        assert!(w.enemies.contains(&tag));
        let value = |mem: &UnitsMemory| {
            mem.side_ended
                .get(&tag)
                .map(|b| side_value_by_battles(&side_prior(), b, SIDE_PRIOR_WEIGHT).value)
        };
        for (won, above) in [(false, true), (true, false)] {
            let mut mem = UnitsMemory::default();
            w.battles_read = true;
            w.battles = vec![Battle {
                id: 7,
                state: Some(enemy_state),
                we_attack: true,
                we_win: Some(won),
                ..Default::default()
            }];
            side_book(&mut mem, &w, &m);
            assert_eq!(
                mem.battle_book.get(&7).map(|b| b.1),
                Some(s.attack_mean.p),
                "booked at the prediction when it began"
            );
            assert!(value(&mem).is_none(), "a running battle moves nothing");
            w.battles.clear();
            side_book(&mut mem, &w, &m);
            let v = value(&mem).expect("the ended battle counts");
            assert_eq!(v > 1.0, above, "won {won}: value {v}");
        }
    }

    /// Cut from a campaign game (85 of 85 Prepare rows settled=false): one operation army had no
    /// group while the standing group plan held every structure order, so Prepare ran its full
    /// days. Settled: each army in the operation's group plan, or nothing left the last structure
    /// pass over the same armies may do for it; an army a pass still wants, or no pass over this
    /// army set, keeps it unsettled.
    #[test]
    fn structure_is_settled_when_nothing_is_left_it_may_do() {
        use crate::exec_units::lines::GroupPlan;
        use crate::exec_units::world::Army;
        let grouped = Army {
            name: "A1".into(),
            group: Some("G".into()),
            ..Default::default()
        };
        let alone = Army {
            name: "Nord".into(),
            ..Default::default()
        };
        let gp = vec![GroupPlan {
            op: "op".into(),
            group: "G".into(),
            enemies: vec![],
            armies: ["A1".to_string()].into_iter().collect(),
            border: BTreeSet::new(),
            objective: None,
            deadline: None,
            ahead: false,
            covers: vec![],
            execute_ahead: None,
        }];
        let present = [&grouped, &alone];
        assert!(
            !structure_covers("op", &present, &gp, None),
            "no pass over these armies yet"
        );
        let wants: BTreeSet<String> = ["Nord".to_string()].into_iter().collect();
        assert!(
            !structure_covers("op", &present, &gp, Some(&wants)),
            "the pass still has an order for Nord"
        );
        assert!(
            structure_covers("op", &present, &gp, Some(&BTreeSet::new())),
            "every structure order was held: settled"
        );
        assert!(structure_covers("op", &[&grouped], &gp, None));
    }

    /// Cut from a live war bed: a group of cover armies stood on an enemy's border at war for the
    /// whole war with no front and no task. Such a group holds that border by one group front;
    /// planned or fronted groups get nothing; a day without a front gives one fault row naming why.
    #[test]
    fn a_group_on_a_border_at_war_with_no_plan_holds_it() {
        use crate::exec_units::lines::GroupPlan;
        use crate::exec_units::world::PlanOrder;
        let w = synth::line(2, 24, 2.0);
        let m = FrontModel::build(
            &w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        );
        let g = w.groups[0].name.clone();
        let mut ledger = Ledger::default();
        let (o, r) = group_tasks(&w, &m, &[], &Cover::default(), &mut ledger, 100, &[]);
        assert_eq!(o.len(), 1, "{r:?}");
        assert_eq!(o[0].tool, "hoi4_army_front");
        assert_eq!(o[0].args["army"], json!(g));
        assert_eq!(o[0].args["against"], json!("E"));
        assert!(!o[0].args["own_states"].as_array().unwrap().is_empty());
        // the next hour, its order pending: nothing again, no fault yet
        let (o2, r2) = group_tasks(&w, &m, &[], &Cover::default(), &mut ledger, 101, &[]);
        assert!(
            o2.is_empty() && !r2.iter().any(|x| x["kind"] == "fault"),
            "{r2:?}"
        );
        // a day on with no front read: one fault row naming the unread order
        let (_, r3) = group_tasks(&w, &m, &[], &Cover::default(), &mut ledger, 100 + DAY, &[]);
        let f: Vec<&Value> = r3
            .iter()
            .filter(|x| x["fault"] == "group_untasked")
            .collect();
        assert_eq!(f.len(), 1, "{r3:?}");
        assert!(
            f[0]["reason"].as_str().unwrap().contains("not read back"),
            "{f:?}"
        );
        // the front read back: nothing, the idle hour forgotten
        let mut fronted = w.clone();
        fronted.groups[0].orders.push(PlanOrder {
            kind: "front".into(),
            ..Default::default()
        });
        let (o4, r4) = group_tasks(
            &fronted,
            &m,
            &[],
            &Cover::default(),
            &mut ledger,
            100 + DAY + 1,
            &[],
        );
        assert!(o4.is_empty() && r4.is_empty(), "{r4:?}");
        assert!(!ledger.gate.contains_key(&format!("untasked:{g}")));
        // a group in a group plan: nothing
        let gp = vec![GroupPlan {
            op: "op".into(),
            group: g.clone(),
            enemies: vec!["E".into()],
            armies: BTreeSet::new(),
            border: BTreeSet::new(),
            objective: None,
            deadline: None,
            ahead: false,
            covers: vec![],
            execute_ahead: None,
        }];
        let (o5, r5) = group_tasks(
            &w,
            &m,
            &gp,
            &Cover::default(),
            &mut Ledger::default(),
            100,
            &[],
        );
        assert!(o5.is_empty() && r5.is_empty());
    }

    /// The cover bed: state 1 the attack army A1 (group AG2) against E; state 2 three cover
    /// divisions on the attacked border; states 3, 4 the cover army A0 (group AG1) on the border of
    /// NF, a war due. Returns the world, its front model, the cover, the due and the targets.
    fn cover_bed() -> (World, FrontModel, Cover, BTreeSet<String>, BTreeSet<String>) {
        use crate::exec_units::world::Group;
        // state 1: the attack army; state 2: three cover divisions on the attacked border;
        // states 3, 4: the cover on the due neighbour's border
        let mut w = synth::two_borders(
            &[(1, 10), (2, 3), (3, 10), (4, 10)],
            &[
                (11, "E", Some(4.0)),
                (12, "NF", Some(12.0)),
                (13, "NF", Some(12.0)),
            ],
            &[(1, 11), (2, 11), (3, 12), (4, 13), (1, 2), (2, 3), (3, 4)],
        );
        let mut attack = w.armies[0].clone();
        attack.name = "A1".into();
        attack.divs.clear();
        attack.group = Some("AG2".into());
        w.armies[0].divs.clear();
        w.armies[0].group = Some("AG1".into());
        for i in 0..w.divs.len() {
            let st = w.divs[i].state.unwrap();
            let a = if st == 1 { 1 } else { 0 };
            w.divs[i].army = Some(if a == 1 { "A1".into() } else { "A0".into() });
            let army = if a == 1 {
                &mut attack
            } else {
                &mut w.armies[0]
            };
            army.divs.push(i);
            *army.states.entry(st).or_default() += 1;
        }
        w.army_index.insert("A1".into(), 1);
        w.armies.push(attack);
        w.groups = vec![
            Group {
                name: "AG1".into(),
                armies: vec!["A0".into()],
                limit: 5,
                ..Default::default()
            },
            Group {
                name: "AG2".into(),
                armies: vec!["A1".into()],
                limit: 5,
                ..Default::default()
            },
        ];
        let (fp, gr) = (FrontParams::default(), GroundRules::vanilla());
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let due: BTreeSet<String> = ["NF".to_string()].into_iter().collect();
        let targets: BTreeSet<String> = ["E".to_string()].into_iter().collect();
        let cover = Cover::of(
            &w,
            alloc::state_sides_covering(&m, &targets, &due),
            due.clone(),
        );
        assert_eq!(
            cover.groups,
            ["AG1".to_string()]
                .into_iter()
                .collect::<BTreeSet<String>>(),
            "{:?}",
            cover.sides
        );
        (w, m, cover, due, targets)
    }

    /// ONE OWNER FOR A COVER FRONT (a war bed: the cover writer wrote the cover group's front 15
    /// times and the orphan release deleted it 10 times, about once a day, because the border was
    /// due, not at war, and no operation drew the group; each release freed 76 divisions and each
    /// rewrite took them back): the writer and the release read the same map
    /// (`Cover::borders`). A cover front of a border due is written once, then neither rewritten
    /// nor released after a day; without the cover's ownership the release deletes it (the cycle).
    #[test]
    fn a_cover_front_of_a_due_border_is_neither_released_nor_rewritten() {
        use crate::exec_units::world::PlanOrder;
        let (mut w, m, cover, _, _) = cover_bed();
        let (o, r) = group_tasks(&w, &m, &[], &cover, &mut Ledger::default(), 100, &[]);
        let ag1 = o
            .iter()
            .position(|o| o.args["army"] == "AG1")
            .expect("the cover front is written");
        assert_eq!(
            (o[ag1].args["against"].clone(), r[ag1]["group_task"].clone()),
            (json!("NF"), json!("cover")),
            "{r:?}"
        );
        // the attack's group AG2 is in no plan here: it gets its hold of E, not the cover's
        // the order took: AG1 has its front over the due border's states
        let ids: Vec<String> = w.armies[0]
            .divs
            .iter()
            .map(|i| w.divs[*i].id.clone())
            .collect();
        let g = w.groups.iter_mut().find(|g| g.name == "AG1").unwrap();
        g.orders = vec![PlanOrder {
            id: 77,
            kind: "front".into(),
            states: vec![3, 4],
            division_ids: ids,
            ..Default::default()
        }];
        assert_eq!(
            cover.holding(&w, &m),
            ["AG1".to_string()]
                .into_iter()
                .collect::<BTreeSet<String>>()
        );
        let mut ledger = Ledger::default();
        let mut st = super::super::capitulation::CapState::default();
        for hour in [100, 101, 100 + DAY, 100 + 3 * DAY] {
            let (o, _) = group_tasks(&w, &m, &[], &cover, &mut ledger, hour, &[]);
            assert!(
                !o.iter().any(|o| o.args["army"] == "AG1"),
                "hour {hour}: the writer does not rewrite a standing cover front: {o:?}"
            );
            let (rel, rows) = super::super::capitulation::release(
                &mut st,
                &w,
                &cover.holding(&w, &m),
                &mut ledger,
                hour,
            );
            assert!(
                rel.is_empty() && rows.is_empty(),
                "hour {hour}: the cover front has its owner: {rows:?}"
            );
        }
        // the old reading: nobody owns it, and it is deleted after a day (the cycle this cuts)
        let mut st = super::super::capitulation::CapState::default();
        let (mut ledger, mut deleted) = (Ledger::default(), 0);
        for hour in [100, 100 + DAY] {
            deleted += super::super::capitulation::release(
                &mut st,
                &w,
                &BTreeSet::new(),
                &mut ledger,
                hour,
            )
            .0
            .len();
        }
        assert!(
            deleted > 0,
            "without the cover's ownership the release deletes the front"
        );
    }

    /// Cut from a lost campaign's first war hour: the cover group (its army mostly on the border
    /// of a war due, a few of its divisions on the attacked enemy's border, the due enemy not yet
    /// at war) in no group plan was fronted against the attacked enemy, then taken by the
    /// operation. Now it holds its cover of the due border only, a plan that names it is refused
    /// with a counted fault row, and the allocation's keeps on the due border are met.
    #[test]
    fn a_cover_group_holds_its_cover_and_never_joins_the_operation() {
        use crate::exec_units::lines::{GroupPlan, GroupPlans};
        let (w, m, cover, due, targets) = cover_bed();
        let (fp, gr) = (FrontParams::default(), GroundRules::vanilla());
        let plan = |g: &str, a: &str| GroupPlan {
            op: "op_e".into(),
            group: g.into(),
            enemies: vec!["E".into()],
            armies: [a.to_string()].into_iter().collect(),
            border: [1, 2].into_iter().collect(),
            objective: None,
            deadline: None,
            ahead: false,
            covers: vec![],
            execute_ahead: None,
        };
        // the old reading: the cover group fronted against the attacked enemy
        let (o, _) = group_tasks(
            &w,
            &m,
            &[plan("AG2", "A1")],
            &Cover::default(),
            &mut Ledger::default(),
            100,
            &[],
        );
        assert_eq!(o.len(), 1);
        assert_eq!(
            o[0].args["against"],
            json!("E"),
            "the fault this cuts: {:?}",
            o[0].args
        );
        // now: its cover of the due border, from the states it stands on there, never the attack
        let (o, r) = group_tasks(
            &w,
            &m,
            &[plan("AG2", "A1")],
            &cover,
            &mut Ledger::default(),
            100,
            &[],
        );
        assert_eq!(o.len(), 1, "{r:?}");
        assert_eq!(o[0].args["army"], json!("AG1"));
        assert_eq!(o[0].args["against"], json!("NF"));
        assert_eq!(o[0].args["own_states"], json!([3, 4]));
        assert_eq!(r[0]["group_task"], json!("cover"));
        // a plan that names the cover group is refused, counted and said; the attack's plan stays
        let mut ledger = Ledger::default();
        let mut gp = GroupPlans::of(&[plan("AG1", "A0"), plan("AG2", "A1")]);
        let rows = refuse_cover_plans(&mut gp, &cover, &mut ledger, 100);
        assert_eq!(
            gp.plans
                .iter()
                .map(|p| p.group.as_str())
                .collect::<Vec<_>>(),
            vec!["AG2"]
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["fault"], json!("cover_group_in_operation"));
        assert_eq!(rows[0]["group"], json!("AG1"));
        // the next hour: counted again, said once a day
        let mut gp = GroupPlans::of(&[plan("AG1", "A0")]);
        assert!(
            refuse_cover_plans(&mut gp, &cover, &mut ledger, 101).is_empty() && gp.plans.is_empty()
        );
        assert_eq!(ledger.gate["cover_group_in_operation"].1, 2);
        // with no group claim from the operation, the allocation's keeps on the due border are met
        let ap = AllocParams {
            focus: targets.clone(),
            war_due: due.clone(),
            ..Default::default()
        };
        let a = alloc::allocate(&w, &m, &fp, &gr, &ap, &BTreeMap::new(), None, 100);
        for s in m.segments.iter().filter(|s| s.tag == "NF") {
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
                "{} keeps {held} of {want}: {:?}",
                s.key,
                a.quota.get(&s.key)
            );
        }
    }

    #[test]
    fn the_execute_conditions_of_plan_rows_evaluate() {
        let w = synth::line(2, 24, 2.0);
        assert_eq!(eval(&json!("at_war_with:E"), &w), Some(true));
        assert_eq!(eval(&json!("at_war_with:X"), &w), Some(false));
        assert_eq!(
            eval(&json!({"all": ["at_war_with:E", "controls_state:1"]}), &w),
            Some(true)
        );
        assert_eq!(
            eval(
                &json!({"any": ["controls_state:1001", "focus_completed:X"]}),
                &w
            ),
            None
        );
        assert_eq!(
            eval(
                &json!({"any": ["controls_state:1001", "date >= 1940.1.1"]}),
                &w
            ),
            Some(false)
        );
        assert_eq!(eval(&json!("capitulated:E"), &w), Some(false));
        assert_eq!(
            go_of(
                &json!("date >= 1"),
                &w,
                &json!({"units": {"go": {"op": true}}}),
                "op"
            ),
            Some(true)
        );
    }

    #[test]
    fn a_method_is_offered_only_with_its_capabilities_proven() {
        assert!(offered("pockets", &None).is_ok());
        let some: Option<BTreeSet<String>> = Some(["hourly_unit_control".to_string()].into());
        let missing = offered("pockets", &some).unwrap_err();
        assert!(missing.contains(&"army_move_direct"));
        let pic = synth::line_picture(4, 96, 2.0);
        let mut lane = UnitsLane::default();
        let plan = json!({"units": {"capabilities_proven": ["hourly_unit_control"]},
            "operations": [{"id": "op1", "enemies": ["E"], "formations": [{"army": "A0"}], "front": {"own_states": [1]}}]});
        let r = lane.decide(&pic, &plan, &[]);
        assert!(
            r.records.iter().any(|x| x["kind"] == "method_not_offered"),
            "{:?}",
            r.records
        );
        assert!(r.records.iter().any(|x| x["kind"] == "allocation"));
        assert!(
            !r.orders.iter().any(|o| o.tool == "hoi4_army_merge"),
            "structure not proven: no merge"
        );
    }

    #[test]
    fn one_hour_from_a_picture_gives_orders_and_a_second_hour_repeats_none() {
        let pic = synth::line_picture(6, 150, 3.0);
        let mut lane = UnitsLane::default();
        let reads = lane.extra_reads(&pic);
        assert!(reads.iter().any(|r| r.0 == "hoi4_supply"));
        let r1 = lane.decide(&pic, &json!({}), &[]);
        assert!(r1.json["segments"].as_u64().unwrap() > 0, "{}", r1.json);
        let mut pic2 = pic.clone();
        pic2.hour += 1;
        let outcomes: Vec<Outcome> = r1
            .orders
            .iter()
            .map(|o| Outcome {
                id: o.id.clone(),
                result: crate::exec_units::OutcomeResult::Pending,
            })
            .collect();
        let r2 = lane.decide(&pic2, &json!({}), &outcomes);
        // nothing that went in hour 1 goes again in hour 2 with the same picture
        for o in &r2.orders {
            assert!(
                !r1.orders
                    .iter()
                    .any(|p| p.tool == o.tool && p.args == o.args),
                "repeated {o:?}"
            );
        }
    }
}
