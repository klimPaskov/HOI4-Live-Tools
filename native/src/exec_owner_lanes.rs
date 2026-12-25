//! The pool owners as lanes of the executor core (exec_loop): each decides every game hour from
//! the picture, with no tool call of its own; its orders go out in the core's batch. A pool with
//! a core lane has one writer: while `plan.executor.core` is true the old tick lane of that pool
//! stays off (`owned_by_core`).
//!
//! A lane whose facts have no picture section yet declares the read as an extra read at most
//! once a game day, or at once on its signal (an empty slot, a changed section), and keeps the
//! body until the next one.
use crate::exec_core::{
    Decision, Expect, ExpectTest, Lane, Memory, MemoryWrite, Order, Outcome, Picture, Result_,
};
use crate::exec_refusal::{self, Cause, Facts, Need, Refusals};
use crate::exec_units::theatre::{
    axis_supply, rank_supply_actions, recovery_levers, supply_cause, supply_read_args,
    OpsShortfall, SupplyPicture, SUPPLY_READ, TRUCKS,
};
use crate::owners;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod prodmix;

type GameHour = i64;
const DAY: GameHour = 24;

/// The pools the core owns while `plan.executor.core` is true (the old tick lanes of these names
/// stay off: one writer per pool). Military factories belong to the core (the plan's production
/// rows are the factories pool's prior needs, never a second writer); the tick's military line
/// writers (the plan line, the stockpile and balance rules, the logistics train line) stand down.
/// Dockyards belong to the core only when the plan has no production rows.
pub const CORE_POOLS: [&str; 7] = [
    "research",
    "construction",
    "factories",
    "dockyards",
    "training",
    "decisions",
    "officer_corps",
];

/// Every pool with a core lane, owned or not (the writers row names each one's writer).
pub const POOLS: [&str; 7] = [
    "research",
    "construction",
    "factories",
    "dockyards",
    "training",
    "decisions",
    "officer_corps",
];

/// Pools the tick writes by a rule of its manage step, not a lane of that name (the dockyard and
/// convoy rules): their tick writer runs whenever the core does not own them.
const TICK_RULE_POOLS: [&str; 1] = ["dockyards"];

/// Whether the old tick lane `name` is off because a core lane owns its pool. The core
/// construction lane reads the construction rows and the construction plan's items that name a
/// state, and its railways ([`construction_plan_jobs`]): the tick's build order step is off.
pub fn owned_by_core(plan: &Value, name: &str) -> bool {
    plan["executor"]["core"] == json!(true) && CORE_POOLS.contains(&name)
}

/// The writer of every core pool, from the one ownership function: "core" (a registered core
/// lane), "tick" (the old tick lane, `tick_lanes` names it) or "off" (the plan turns the pool off).
/// A pool with no writer, or with two, is a fault row: never silence.
pub fn pool_writers(plan: &Value, core_lanes: &[&str], tick_lanes: &[&str]) -> (Value, Vec<Value>) {
    let mut writers = serde_json::Map::new();
    let mut faults = Vec::new();
    for pool in POOLS {
        let core = owned_by_core(plan, pool);
        let in_core = core_lanes.contains(&pool);
        let in_tick = tick_lanes.contains(&pool) || (TICK_RULE_POOLS.contains(&pool) && !core);
        let off = pool == "construction" && plan["construction"] == json!(false);
        let writer = match (core && in_core, in_tick) {
            (true, false) => json!("core"),
            (false, true) => json!("tick"),
            (true, true) => {
                faults.push(json!({"kind": "fault", "by": format!("pool:{pool}"), "chose": {"id": pool},
                    "why": "two writers: the core lane owns the pool and the tick lane still runs"}));
                json!("core+tick")
            }
            (false, false) if off => json!("off"),
            (false, false) => {
                faults.push(
                    json!({"kind": "fault", "by": format!("pool:{pool}"), "chose": {"id": pool},
                    "why": if core {
                        "no writer: the core owns the pool and no core lane of it is registered"
                    } else {
                        "no writer: the core does not own the pool and no tick lane of it runs"
                    }}),
                );
                Value::Null
            }
        };
        writers.insert(pool.to_string(), writer);
    }
    let row = json!({"kind": "writers", "by": "pool:owners", "writers": writers,
        "core": plan["executor"]["core"] == json!(true), "faults": faults.len()});
    (row, faults)
}

/// Whether the game's own alert `name` stands in the picture's alerts section.
/// Outcome codes that are not the game's word on an order: it never ran (dropped at a run
/// call's end, no receipt, never posted), its route failed (no in-process route, input busy, a
/// read-back that failed) or it was never seen. The order is simply due again at the next
/// decision; only a refusal by the game's own check may hold a pick until its reads change
/// (live 1936: training's one order ended never_ran:run_call_ended and the kind stayed held 31 of
/// 32.6 days).
const NOT_THE_GAMES_WORD: &[&str] = &[
    "never_ran",
    "no_receipt",
    "never_seen",
    "ui_route_only",
    "inproc_route_unavailable",
    "input_busy",
    "input_readback_failed",
    "run_call_ended",
    "timeout",
];

/// Route refusals among them: the same order answers the same until the route changes (a
/// module family switched on, a new build), so a lane holds it instead of sending it hourly.
const ROUTE_REFUSALS: &[&str] = &[
    "ui_route_only",
    "inproc_route_unavailable",
    "module_declined",
];

/// The game's own refusal code of an outcome, None for an applied, pending or deferred order and
/// for an outcome that is not the game's word ([`NOT_THE_GAMES_WORD`]).
pub(crate) fn games_refusal(result: &Result_) -> Option<&str> {
    match result {
        Result_::Refused(why) | Result_::Diverged(why)
            if !NOT_THE_GAMES_WORD.iter().any(|c| why.contains(c)) =>
        {
            Some(why.as_str())
        }
        _ => None,
    }
}

/// An outcome that is not the game's word: the order is due again (its code, for the record).
pub(crate) fn due_again(result: &Result_) -> Option<&str> {
    match result {
        Result_::Refused(why) | Result_::Diverged(why)
            if NOT_THE_GAMES_WORD.iter().any(|c| why.contains(c)) =>
        {
            Some(why.as_str())
        }
        _ => None,
    }
}

fn alert_up(pic: &Picture, name: &str) -> bool {
    pic.get("alerts").is_some_and(|b| {
        b["alerts"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|a| a["alert"] == json!(name))
    })
}

/// Whether a core lane writes its pool, as `owned_by_core` last said; asked again every game day
/// (a plan that drops or adds its rows moves the pool between the core and the tick).
#[derive(Default, Clone, Copy)]
struct Gate(Option<(GameHour, bool)>);

impl Gate {
    fn owns(&self) -> bool {
        self.0.is_some_and(|(_, o)| o)
    }
    /// the lane decides to learn: the first hour, then once a game day
    fn asking(&self, hour: GameHour) -> bool {
        self.0.is_none_or(|(at, _)| hour - at >= DAY)
    }
    fn set(&mut self, plan: &Value, pool: &str, hour: GameHour) -> bool {
        let o = owned_by_core(plan, pool);
        if self.0.is_none_or(|(at, was)| was != o || hour - at >= DAY) {
            self.0 = Some((hour, o));
        }
        o
    }
}

/// The game's idle alert of a pool the core lane writes: standing a game day is a fault row
/// (repeated daily while it stands), so an owner that decides nothing is never silent. The hours
/// the alert stands are split by what the owner did with them, in one `pool_day` row a game day:
/// `nothing` (the pool had room and its owner decided nothing: idleness), `declined` (the owner
/// judged the options and declined them by value, the best one's value named), `acted` (an order
/// of the owner's was out) and `not_idle` (the pool's own read says it has no room).
#[derive(Default)]
struct IdleWatch {
    since: Option<GameHour>,
    /// the last hour the lane saw the alert up on a fresh read
    last: Option<GameHour>,
    told: Option<GameHour>,
    /// the owner's last verdict on the pool (set by the lane after it decides)
    verdict: Verdict,
    /// the day being counted and its hours by kind: nothing, declined, acted, not_idle
    day: Option<GameHour>,
    hours: [GameHour; 4],
    /// the best declined option's value seen in the day
    best_declined: Option<f64>,
    /// the last hour the alert's hours were counted to
    counted: Option<GameHour>,
}

/// What the owner did with the pool at its last decision.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Verdict {
    /// no judgement recorded: an alert-up hour is idleness
    #[default]
    Nothing,
    /// judged every option and declined them by value; the best one's value
    Declined(f64),
    /// an order of the owner's is out
    Acted,
    /// the owner judged that no option is open to it (none affordable, allowed or offered)
    NoRoom,
}

/// The longest gap between two sightings of a standing alert that still counts as one stand: a
/// lane is decided only while it is due, so an alert that fell and rose again between its hours
/// is never seen down (live 1939: a fault row every game day for pools idle 0.3-2.4 of 33 days).
const ALERT_GAP: GameHour = 6;

impl IdleWatch {
    /// The owner's verdict at its decision: declined by value (the best option's value), acted
    /// (an order out) or nothing.
    fn judged(&mut self, v: Verdict) {
        self.verdict = v;
    }

    /// The day row of the hours counted, when the game day turned (or none counted).
    fn day_row(&mut self, pic: &Picture, alert: &str, pool: &str) -> Option<Value> {
        let today = pic.hour / DAY;
        let prev = self.day.replace(today);
        if prev.is_none_or(|d| d == today) || self.hours.iter().all(|h| *h == 0) {
            return None;
        }
        let [nothing, declined, acted, not_idle] = std::mem::take(&mut self.hours);
        let best = self.best_declined.take();
        Some(
            json!({"kind": "pool_day", "by": format!("pool:{pool}"), "chose": {"id": alert},
            "hours": {"nothing": nothing, "declined": declined, "acted": acted, "not_idle": not_idle},
            "best_declined_value": best,
            "why": format!("the {alert} alert stood {} game hours of the day: {nothing} with nothing decided (idle), {declined} declined by value{}, {acted} with an order out, {not_idle} with the pool's own read showing no room",
                nothing + declined + acted + not_idle,
                best.map(|b| format!(" (best option {b:+.2})")).unwrap_or_default())}),
        )
    }

    /// `own`: the pool's own read where the lane has one (free slots, idle factories, queued
    /// lines): it overrules the alert. Live, the picture's alerts section was read once and
    /// "kept" on 1543 of 1545 pictures (its input fingerprint does not move when the alerts do),
    /// so an alert alone is no proof that it still stands.
    fn see(
        &mut self,
        pic: &Picture,
        alert: &str,
        pool: &str,
        owns: bool,
        own: Option<bool>,
    ) -> Vec<Value> {
        let mut out: Vec<Value> = self.day_row(pic, alert, pool).into_iter().collect();
        // the alerts read must be of this hour's picture: a stale section says nothing now
        let fresh = pic
            .sections
            .get("alerts")
            .is_some_and(|s| s.error.is_none() && pic.hour - s.hour <= 1);
        if !owns || !fresh || !alert_up(pic, alert) {
            self.counted = None;
        } else {
            // the hours since the last count (a lane decided only while due sees the alert at its
            // hours; a gap longer than a stand's is one hour)
            let dh = self
                .counted
                .map(|c| pic.hour - c)
                .filter(|g| (1..=ALERT_GAP).contains(g))
                .unwrap_or(1);
            if self.counted != Some(pic.hour) {
                let k = match (self.verdict, own) {
                    (Verdict::Declined(b), _) => {
                        self.best_declined = Some(self.best_declined.map_or(b, |x: f64| x.max(b)));
                        1
                    }
                    (_, Some(false)) | (Verdict::NoRoom, _) => 3,
                    (Verdict::Acted, _) => 2,
                    (Verdict::Nothing, _) => 0,
                };
                self.hours[k] += dh;
            }
            self.counted = Some(pic.hour);
        }
        let declined = matches!(self.verdict, Verdict::Declined(_) | Verdict::NoRoom);
        if !owns || !fresh || !alert_up(pic, alert) || own == Some(false) || declined {
            self.since = None;
            self.last = None;
            return out;
        }
        if self.last.is_some_and(|l| pic.hour - l > ALERT_GAP) {
            self.since = None;
        }
        self.last = Some(pic.hour);
        let since = *self.since.get_or_insert(pic.hour);
        if pic.hour - since >= DAY && self.told.is_none_or(|t| pic.hour - t >= DAY) {
            self.told = Some(pic.hour);
            out.push(json!({"kind": "fault", "by": format!("pool:{pool}"), "chose": {"id": alert},
                "why": format!("the game's {alert} alert has stood {} game hours while the core lane writes the pool (seen up on every read{})", pic.hour - since,
                    if own.is_some() { ", and the pool's own read agrees" } else { "; the alert is the only read of this pool" })}));
        }
        out
    }
}

/// The value a decline line names ("<key>: worth <v> ...").
fn worth_of(line: &str) -> Option<f64> {
    let rest = line.split(": worth ").nth(1)?;
    rest.split_whitespace()
        .next()?
        .trim_end_matches(',')
        .parse()
        .ok()
}

/// The core lanes of the pool owners, in the order of their measured idle days.
pub fn lanes() -> Vec<Box<dyn Lane>> {
    vec![
        Box::new(Routed(ResearchLane::default())),
        Box::new(Routed(ConstructionLane::default())),
        Box::new(Routed(FactoriesLane::default())),
        Box::new(Routed(DockyardsLane::default())),
        Box::new(Routed(TrainingLane::default())),
        Box::new(Routed(DecisionsLane::default())),
        Box::new(Routed(OfficerCorpsLane::default())),
        // every enemy at war with its reach (land, sea, air) and a sea enemy's landing assessment (exec_theatre)
        Box::new(Routed(crate::exec_theatre::TheatreLane::default())),
        // the wings' bases and missions over the units lane's operations and the sea theatres (exec_air)
        Box::new(Routed(crate::exec_air::AirLane::default())),
        // the supply recovery of the running operations' starving armies (acts, closes by effect)
        Box::new(Routed(SupplyLane::default())),
        // the monthly economy row the loop scores (decides nothing)
        Box::new(crate::exec_economy::EconomyLane::default()),
    ]
}

/// A pool lane whose choose records name the route each of its orders takes (`routes`: tool ->
/// in_process or input), so the record says what an order costs the server.
pub struct Routed<L: Lane>(pub L);

impl<L: Lane> Lane for Routed<L> {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn sections(&self) -> &[&'static str] {
        self.0.sections()
    }
    fn extra_reads(&self, pic: &Picture, mem: &dyn Memory) -> Vec<(String, Value)> {
        self.0.extra_reads(pic, mem)
    }
    fn due(&self, pic: &Picture, mem: &dyn Memory) -> bool {
        self.0.due(pic, mem)
    }
    fn assumptions(&self, mem: &dyn Memory) -> Vec<crate::exec_core::Assumption> {
        self.0.assumptions(mem)
    }
    fn decide(
        &mut self,
        pic: &Picture,
        mem: &dyn Memory,
        plan: &Value,
        outcomes: &[Outcome],
        broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = self.0.decide(pic, mem, plan, outcomes, broken);
        if !d.orders.is_empty() {
            let routes: serde_json::Map<String, Value> = d
                .orders
                .iter()
                .map(|o| (o.tool.clone(), json!(route_of(&o.tool))))
                .collect();
            for r in d.records.iter_mut().filter(|r| r["kind"] == "choose") {
                r["routes"] = json!(routes);
            }
        }
        d
    }
}

/// The lanes of the pool owners (their names as orders carry them).
pub const OWNER_LANES: [&str; 6] = [
    "research",
    "construction",
    "factories",
    "training",
    "decisions",
    "officer_corps",
];

/// How an order kind reaches the game: "in_process" (a batch takes it: the game's own command,
/// milliseconds) or "input" (the panels and the mouse: seconds of the whole server).
pub fn route_of(tool: &str) -> &'static str {
    if crate::image_route::BATCH_ORDERS.contains(&tool) {
        "in_process"
    } else {
        "input"
    }
}

/// Whether a pool owner's order the batch refused `ui_route_only` stays refused instead of going
/// alone by the input route: every kind with an in-process route (its family switched off or not
/// live-passed is a refusal the lane holds, never seconds of input on its own).
pub fn no_input_fallback(lane: &str, tool: &str) -> bool {
    OWNER_LANES.contains(&lane) && route_of(tool) == "in_process"
}

/// The same judged on the order: an order its lane marked `input_once` (a research order's first
/// route refusal) goes once alone by the input route; the lane holds the object after that.
pub fn no_input_fallback_of(o: &Order) -> bool {
    !o.input_once && no_input_fallback(o.lane, &o.tool)
}

/// A branch's best spirit: (rank, score, spirit, slot arg, category, cost, why).
type SpiritPick = (u8, f64, String, String, String, f64, String);

/// The game year of an hour (365-day calendar from year -5000, as `date.raw`).
fn year_of(hour: GameHour) -> i64 {
    hour / 24 / 365 - 5000
}

// ---------------------------------------------------------------------------------------------
// Research

/// Research slots: every empty slot takes the open technology of most value (owners::tech_value:
/// effects and unlocks per research cost, the stake of the plan's targets, the path to a
/// research target); the plan's research rows (`research_path`, `research_priority`) rank first. A technology the game did not take is
/// held until the researched set changes; it is never sent again unchanged.
#[derive(Default)]
pub struct ResearchLane {
    /// the technology read (available, details, toward) and the researched count it was read at
    offer: Option<(GameHour, u64, Value)>,
    /// tech -> researched signature it was held at (a route refusal, a refused sibling)
    held: HashMap<String, u64>,
    /// technologies the game refused, held on their cause (exec_refusal)
    refusals: Refusals,
    /// order id -> tech, for the outcomes
    sent: HashMap<String, String>,
    /// the plan's research.tech goals at the last decision (asked of the read as `toward`)
    goals: Vec<String>,
    /// slot -> hour of an order not yet judged (the slot is not ordered again meanwhile)
    waiting: HashMap<i64, GameHour>,
    /// tech -> the hour its order's route refused it (the module declined, no in-process route):
    /// held as the game's refusal is, until the researched set changes or a game day passes
    route_held: HashMap<String, GameHour>,
    /// techs whose order had its one try alone by the input route after a route refusal
    input_tried: HashSet<String>,
    /// the slots read (hoi4_research) and its hour, when the image's research section has none
    slots: Option<(GameHour, Value)>,
    /// the hour the game's research_slot_available alert rose (the offer read before it is stale)
    alert_since: Option<GameHour>,
    gate: Gate,
    watch: IdleWatch,
}

const TECH_READ: &str = "hoi4_technology_list";
/// The slots: the server's own live read. The image's `research` section is the research bonuses
/// (hoi4_research_extras) on macOS; it carries the slots only on the single-read fallback.
const SLOTS_READ: &str = "hoi4_research";
const SLOT_ALERT: &str = "research_slot_available";

/// The research lane's reading of a held technology's condition: the researched set's signature.
struct ResearchFacts(u64);

impl Facts for ResearchFacts {
    fn holds(&self, need: &Need) -> Option<bool> {
        match need {
            Need::Changed { sig, .. } => Some(*sig != self.0),
            _ => None,
        }
    }
}

impl ResearchLane {
    fn signature(body: &Value) -> u64 {
        owners::signature(&(
            body["researched_count"].as_u64(),
            body["researched"].as_array().map(Vec::len),
        ))
    }
    fn args(goals: &[String]) -> Value {
        if goals.is_empty() {
            json!({"available": true})
        } else {
            json!({"available": true, "toward": goals})
        }
    }
    /// The section body when it carries the slots (the fallback reads hoi4_research itself).
    fn on_image(pic: &Picture) -> Option<&Value> {
        pic.get("research").filter(|b| b["slots"].is_array())
    }
    /// The slots of this hour: the image's, else this hour's read, else the one kept.
    fn slots_now(&self, pic: &Picture) -> Option<Value> {
        Self::on_image(pic)
            .or_else(|| pic.extra(SLOTS_READ, &json!({})))
            .cloned()
            .or_else(|| self.slots.as_ref().map(|(_, b)| b.clone()))
    }
    /// A slot is known or signalled empty.
    fn slot_free(&self, pic: &Picture) -> bool {
        alert_up(pic, SLOT_ALERT)
            || self
                .slots_now(pic)
                .is_some_and(|b| !Self::empty_slots(&b).is_empty())
    }
    fn empty_slots(body: &Value) -> Vec<i64> {
        body["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["researching"].is_null())
            .filter_map(|r| r["slot"].as_i64())
            .collect()
    }
}

impl Lane for ResearchLane {
    fn name(&self) -> &'static str {
        "research"
    }
    fn sections(&self) -> &[&'static str] {
        &["research", "alerts"]
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        if !self.gate.owns() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let alert = alert_up(pic, SLOT_ALERT);
        // the slots, when the image has none: on the game's alert, while an order waits for its
        // judgement, while a kept read shows a free slot, and once a game day
        if Self::on_image(pic).is_none()
            && (alert
                || !self.waiting.is_empty()
                || self.slots.as_ref().is_none_or(|(at, b)| {
                    pic.hour - *at >= DAY || !Self::empty_slots(b).is_empty()
                }))
        {
            out.push((SLOTS_READ.to_string(), json!({})));
        }
        if !self.slot_free(pic) {
            return out;
        }
        // the offer: read when nothing is held, a day after the last read, once the researched
        // set moved, or when the alert rose after it
        let sig = self.slots_now(pic).map_or(0, |b| Self::signature(&b));
        let stale = self.offer.as_ref().is_none_or(|(at, was, _)| {
            *was != sig
                || pic.hour - *at >= DAY
                || (alert && self.alert_since.is_none_or(|s| *at < s))
        });
        if stale {
            out.push((TECH_READ.to_string(), Self::args(&self.goals)));
        }
        out
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.gate.asking(pic.hour)
            || (self.gate.owns() && (self.slot_free(pic) || !self.waiting.is_empty()))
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
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "research", pic.hour) {
            return d;
        }
        if let Some(b) = pic.extra(SLOTS_READ, &json!({})) {
            self.slots = Some((pic.hour, b.clone()));
        }
        if alert_up(pic, SLOT_ALERT) {
            self.alert_since.get_or_insert(pic.hour);
        } else {
            self.alert_since = None;
        }
        let own = self
            .slots_now(pic)
            .map(|b| !Self::empty_slots(&b).is_empty());
        d.records
            .extend(self.watch.see(pic, SLOT_ALERT, "research", true, own));
        let Some(body) = self.slots_now(pic) else {
            return d;
        };
        let body = &body;
        let sig = Self::signature(body);
        for o in outcomes {
            let slot = o.id.split(':').nth(1).and_then(|n| n.parse::<i64>().ok());
            if matches!(o.result, Result_::Pending) {
                continue;
            }
            // only the game's own refusal holds a tech; an order that never reached it is due again
            let not_taken = games_refusal(&o.result).map(str::to_string);
            if let Some(slot) = slot {
                self.waiting.remove(&slot);
            }
            // THE ROUTE'S REFUSAL IS NOT RESENT HOURLY: a module that declined the order, or a
            // kind with no in-process route, answers the same next hour (a recorded 150-day bed:
            // one slot's technology sent every hour, 1,234 ui_route_only and 3,836 input_busy
            // rows); held like the game's refusal until the researched set changes or a day passes
            if let (Some(why), Some(tech)) = (due_again(&o.result), self.sent.get(&o.id)) {
                if ROUTE_REFUSALS.iter().any(|c| why.contains(c)) {
                    self.held.insert(tech.clone(), sig);
                    // its one try by the screen was had (the module refuses a technology the
                    // game's own check refuses, and the screen's verdict came back): held until
                    // the researched set changes, never re-asked daily; the slot takes the next
                    // technology meanwhile
                    let tried = self.input_tried.contains(tech);
                    if !tried {
                        self.route_held.insert(tech.clone(), pic.hour);
                    }
                    d.records.push(json!({"kind": "hold", "by": "pool:research", "chose": {"id": tech},
                        "why": format!("its route refused it ({why}): held until the researched set changes{}",
                            if tried { " (its one try by the screen was had)" } else { " or a game day passes" })}));
                }
            }
            if let (Some(why), Some(tech)) = (not_taken, self.sent.get(&o.id).cloned()) {
                // the cause: no longer offered (owned, closed) is impossible for the run; else the
                // files' verdict missed a gate, which only a change of the researched set can open
                let offered = self.offer.as_ref().is_some_and(|(_, _, r)| {
                    r["technologies"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|t| t == tech.as_str()))
                });
                let cause = if offered {
                    Cause::Missing(Need::Changed {
                        what: "the researched set".into(),
                        sig,
                    })
                } else {
                    Cause::Impossible("not offered by the technology read".into())
                };
                d.records.push(self.refusals.refuse(
                    "pool:research",
                    &tech,
                    &why,
                    exec_refusal::classify(&why, cause),
                    pic.hour,
                ));
                // a sub-technology the game refused: its siblings under the same parent wait too
                // (the tree's structure, the read's sub_of), until the researched set changes
                if let Some((_, _, offer)) = &self.offer {
                    if let Some(parent) = offer["sub_of"][&tech].as_str() {
                        let siblings: Vec<String> = offer["sub_of"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .filter(|(k, p)| p.as_str() == Some(parent) && **k != tech)
                            .map(|(k, _)| k.clone())
                            .collect();
                        for s in &siblings {
                            self.held.insert(s.clone(), sig);
                        }
                        if !siblings.is_empty() {
                            d.records.push(json!({"kind": "hold", "by": "pool:research", "chose": {"id": parent},
                                "why": format!("the game refused {tech}, a sub-technology of {parent}: its siblings {} wait until the researched set changes", siblings.join(", "))}));
                        }
                    }
                }
            }
        }
        // an order unjudged for a day no longer reserves its slot
        self.waiting.retain(|_, at| pic.hour - *at < DAY);
        self.held.retain(|_, at| *at == sig);
        d.records.extend(
            self.refusals
                .release("pool:research", &ResearchFacts(sig), pic.hour),
        );
        d.records
            .extend(self.refusals.daily("pool:research", pic.hour));
        for (tech, at) in &self.route_held {
            if pic.hour - *at >= DAY {
                self.held.remove(tech);
            }
        }
        self.route_held.retain(|t, _| self.held.contains_key(t));
        // the offer: this hour's read (with the plan's goals when the read carries them), else
        // the one kept
        self.goals = owners::tech_goals(plan);
        // the technologies other lanes' refused orders wait on (a building's unlock): goals too
        let needs: Vec<(String, String)> = mem
            .get(RESEARCH_NEEDS)
            .and_then(|v| v["needs"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|n| {
                Some((
                    n["tech"].as_str()?.to_string(),
                    n["for"].as_str().unwrap_or("?").to_string(),
                ))
            })
            .collect();
        for (t, _) in &needs {
            if !self.goals.contains(t) {
                self.goals.push(t.clone());
            }
        }
        for args in [Self::args(&self.goals), json!({"available": true})] {
            if let Some(read) = pic.extra(TECH_READ, &args) {
                self.offer = Some((pic.hour, sig, read.clone()));
                break;
            }
        }
        let Some((_, _, offer)) = &self.offer else {
            return d;
        };
        let busy: BTreeSet<&str> = body["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["researching"].as_str())
            .collect();
        let year = year_of(pic.hour);
        // the plan's rows: `research_path` entries due by their year or `not_before` date, in
        // order, then `research_priority`
        let words = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect()
        };
        let mut rows: Vec<String> = Vec::new();
        for step in plan["research_path"].as_array().into_iter().flatten() {
            let due = match step["not_before"]
                .as_str()
                .and_then(crate::plan_predicate::date_hour)
            {
                Some(at) => pic.hour >= at,
                None => step["year"].as_i64().unwrap_or(0) <= year,
            };
            if due {
                rows.extend(words(&step["techs"]));
            }
        }
        rows.extend(words(&plan["research_priority"]));
        let open: Vec<String> = offer["technologies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str().map(str::to_string))
            .filter(|t| {
                !busy.contains(t.as_str())
                    && !self.held.contains_key(t)
                    && !self.refusals.is_held(t)
            })
            .collect();
        let in_time = |t: &str, ahead: i64| {
            offer["start_years"][t]
                .as_i64()
                .is_none_or(|y| y <= year + ahead)
        };
        let mut ranked: Vec<(u8, f64, String, String)> = Vec::new();
        for ahead in [0, 1] {
            for t in open.iter().filter(|t| in_time(t, ahead)) {
                // a technology on the path to one a refused order waits on ranks under the plan's rows
                let needed = needs.iter().find(|(n, _)| {
                    n == t
                        || offer["toward"][n]
                            .as_array()
                            .is_some_and(|p| p.iter().any(|x| x == t.as_str()))
                });
                let (rank, value, why) = match (rows.iter().position(|r| r == t), needed) {
                    (Some(i), _) => (3, -(i as f64), "the plan's research row".to_string()),
                    (None, Some((n, k))) => (
                        2,
                        0.0,
                        format!("a refused order ({k}) waits on {n}: researched toward it"),
                    ),
                    (None, None) => match owners::tech_value(t, offer, plan, pic.hour) {
                        Some((v, why)) => (1, v, why),
                        None => (0, 0.0, "no valuation: oldest first".to_string()),
                    },
                };
                ranked.push((rank, value, t.clone(), why));
            }
            if !ranked.is_empty() {
                break;
            }
        }
        ranked.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.total_cmp(&a.1))
                .then(
                    offer["start_years"][&a.2]
                        .as_i64()
                        .cmp(&offer["start_years"][&b.2].as_i64()),
                )
                .then(a.2.cmp(&b.2))
        });
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for slot in Self::empty_slots(body) {
            if self.waiting.contains_key(&slot) {
                continue;
            }
            let Some(pick) = ranked.iter().find(|r| !taken.contains(&r.2)) else {
                d.records.push(json!({"kind": "hold", "by": "pool:research",
                    "chose": {"id": format!("slot:research:{slot}")},
                    "why": "no open technology the game has not refused since the researched set last changed"}));
                break;
            };
            taken.insert(pick.2.clone());
            let id = format!("research:{slot}:{}", pick.2);
            let mut o = Order::new(
                "research",
                id.clone(),
                "hoi4_research_start",
                json!({"technology": pick.2, "slot": slot}),
            );
            o.objects = vec![format!("slot:research:{slot}")];
            // the ledger holds a refusal by (tool, slot, cause): the cause names the technology
            o.cause = format!("{sig}:{}", pick.2);
            o.value = pick.1;
            o.facts = vec!["research".into()];
            o.max_age = DAY;
            // a technology's first route refusal goes once alone by the screen; after that its
            // route refusal holds it (a slot left empty costs more than one input turn)
            o.input_once = self.input_tried.insert(pick.2.clone());
            // the effect is seen in the section only where it carries the slots (else the order
            // tool's verdict judges it)
            if Self::on_image(pic).is_some() {
                o.expect = Some(Expect {
                    section: "research".into(),
                    path: format!("/slots/{slot}/researching"),
                    test: ExpectTest::Equals(json!(pick.2)),
                });
            }
            self.sent.insert(id, pick.2.clone());
            self.waiting.insert(slot, pic.hour);
            let rejected: Vec<Value> = ranked
                .iter()
                .filter(|r| r.2 != pick.2 && !taken.contains(&r.2))
                .take(3)
                .map(|r| json!({"id": r.2, "value": r.1, "why": "lower value"}))
                .collect();
            d.records
                .push(json!({"kind": "choose", "by": "pool:research",
                "chose": {"id": pick.2, "objects": [format!("slot:research:{slot}")],
                          "order": "hoi4_research_start", "rank": pick.0, "value": pick.1},
                "why": format!("{}; {}", pick.3, owners::TECH_SCALE), "rejected": rejected}));
            d.orders.push(o);
        }
        d
    }
}

// ---------------------------------------------------------------------------------------------
// Construction

/// Idle civilian factories: the default jobs of owners::construction_default (factories,
/// dockyards against a dated naval target) in the unexposed states with the best infrastructure
/// and room. Lines, not buildings, keep the factories busy (each project takes at most 15): about
/// idle / 15 + 1 lines. A (building, state) the game refused is held on its cause (exec_refusal)
/// until that cause reads cleared: its technology researched, its state's row changed.
/// The room comes from the state table (a pure memory read: hoi4_state_slots takes the input
/// lease and is no read for the core). A lane that owns idle factories and places nothing says
/// why in a row once a game day.
#[derive(Default)]
pub struct ConstructionLane {
    /// hoi4_economy: (hour, body)
    economy: Option<(GameHour, Value)>,
    /// own states with room (hour, hoi4_states table rows)
    states: Option<(GameHour, Value)>,
    /// "building:state" orders the game refused, held on their cause (exec_refusal): a building
    /// whose unlock is not researched waits on that technology in every state, a state's own
    /// refusal on that state's row
    refusals: Refusals,
    /// the unlock of the refused buildings (hoi4_technology_list enabling): (hour, read)
    enabling: Option<(GameHour, Value)>,
    /// the technologies published for the research lane (the last write)
    published: Vec<String>,
    /// order id -> "building:state"
    sent: HashMap<String, String>,
    /// the construction plan's items queued (their id, else their order) and the order id -> item
    plan_queued: HashSet<String>,
    plan_sent: HashMap<String, String>,
    /// the queue signature an order went out at (no second order until the queue moves or a day)
    waiting: Option<(GameHour, u64)>,
    /// the hour the last "places nothing" row was written
    told: Option<GameHour>,
    /// the hour the last economy_crosscheck row was written (one a day)
    crosschecked: Option<GameHour>,
    gate: Gate,
    watch: IdleWatch,
}

const CIV_ALERT: &str = "free_civilian_factories";
const MIL_ALERT: &str = "free_military_factories";

const ECONOMY: &str = "hoi4_economy";
const STATES: &str = "hoi4_states";

/// The state table's own states with a free shared slot (the table answers a country tag query
/// only: the player's, from the economy read).
/// Every own state (the state table answers a country tag query only).
fn own_states_args(tag: &str) -> Value {
    json!({"query": tag, "owned_only": true, "limit": 512})
}

fn room_args(tag: &str) -> Value {
    json!({"query": tag, "owned_only": true, "min_free_slots": 1, "limit": 128})
}

/// The research needs a lane's refused orders wait on (exec_refusal): {"hour", "needs": [{"tech",
/// "for"}]}; written by the construction lane, ranked by the research lane.
pub(crate) const RESEARCH_NEEDS: &str = "research:needs";

/// The construction lane's reading of a held order's condition.
struct ConstructionFacts<'a> {
    enabling: Option<&'a Value>,
    states: Option<&'a Value>,
}

impl Facts for ConstructionFacts<'_> {
    fn holds(&self, need: &Need) -> Option<bool> {
        match need {
            // researched once the unlock read names it researched (the read is daily)
            Need::Tech(t) => {
                let e = self.enabling?;
                let rows = e["enabling"].as_object()?;
                rows.values()
                    .find(|r| {
                        r["by"]
                            .as_array()
                            .is_some_and(|b| b.iter().any(|x| x == t.as_str()))
                    })
                    .map(|r| r["researched"] == json!(true))
            }
            Need::Changed { what, sig } => {
                let id: i64 = what
                    .strip_prefix("state ")?
                    .split(' ')
                    .next()?
                    .parse()
                    .ok()?;
                Some(ConstructionLane::state_sig(self.states?, id) != *sig)
            }
            _ => None,
        }
    }
}

impl ConstructionLane {
    fn enabling_args(buildings: &[String]) -> Value {
        json!({"available": true, "enabling": buildings})
    }
    /// The buildings with a held refusal.
    fn held_buildings(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .refusals
            .keys()
            .filter_map(|k| k.split(':').next().map(str::to_string))
            .collect();
        out.sort();
        out.dedup();
        out
    }
    /// The signature of one state's row in the state table (its room, owner, buildings).
    fn state_sig(states: &Value, id: i64) -> u64 {
        let row = states["states"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["id"].as_i64() == Some(id));
        owners::signature(&row.map(|r| r.to_string()))
    }
    /// The cause of a refusal of "building:state" read from live state: the building's unlock not
    /// researched (the technology on the shortest path to it), else the state's own row.
    fn construction_cause(&self, key: &str) -> Cause {
        let (building, state) = key.split_once(':').unwrap_or((key, ""));
        if let Some(t) = self.enabling.as_ref().and_then(|(_, r)| {
            let row = &r["enabling"][building];
            (row["researched"] == json!(false))
                .then(|| {
                    // the unlocking technology itself (the path's end): the research lane walks the path
                    row["toward"]
                        .as_array()
                        .and_then(|p| p.last())
                        .and_then(Value::as_str)
                        .or(row["by"][0].as_str())
                        .map(str::to_string)
                })
                .flatten()
        }) {
            return Cause::Missing(Need::Tech(t));
        }
        let sig = state
            .parse()
            .ok()
            .and_then(|id| self.states.as_ref().map(|(_, r)| Self::state_sig(r, id)))
            .unwrap_or(0);
        Cause::Missing(Need::Changed {
            what: format!("state {state} row"),
            sig,
        })
    }
    /// The technology a building waits on in every state, when a refusal of it does.
    fn waits_on_tech(&self, building: &str) -> Option<String> {
        self.refusals
            .keys()
            .filter(|k| k.split(':').next() == Some(building))
            .find_map(|k| match &self.refusals.held(k)?.cause {
                Cause::Missing(Need::Tech(t)) => Some(t.clone()),
                _ => None,
            })
    }
    fn queue_sig(pic: &Picture) -> u64 {
        pic.sections.get("construction").map_or(0, |s| s.counter)
    }
    fn tag(&self) -> Option<String> {
        self.economy
            .as_ref()
            .and_then(|(_, e)| e["player"].as_str().map(str::to_string))
    }
    fn idle(&self) -> i64 {
        self.economy.as_ref().map_or(0, |(_, e)| {
            e["civilian_factories_idle"]
                .as_i64()
                .or(e["civilian_factories_available_for_projects"].as_i64())
                .unwrap_or(0)
        })
    }
    /// The civilian factories construction may still take, and the inputs when the economy read
    /// and the game disagree. The read (pool after consumer goods and trade, minus the factories
    /// on queued projects) is checked against the game's own free_civilian_factories alert: while
    /// the alert stands the game says factories are free, so a read of none is wrong (seen
    /// 1938-39: the read showed no room 12 months with an empty queue while the alert stood 404
    /// days) and the room is at least one project's. Without the alert the read stands.
    fn room(&self, pic: &Picture) -> (i64, Option<Value>) {
        let read = self.idle();
        if read > 0 || !alert_up(pic, CIV_ALERT) {
            return (read, None);
        }
        let e = self.economy.as_ref().map(|(_, e)| e);
        let field = |k: &str| e.map_or(json!("UNKNOWN:economy"), |e| e[k].clone());
        (
            1,
            Some(json!({"alert": CIV_ALERT, "read_idle": read,
            "pool": field("civilian_factories_available_for_projects"),
            "on_construction": field("civilian_factories_on_construction"),
            "projects_queued": field("construction_projects_queued"),
            "civilian": e.map_or(json!("UNKNOWN:economy"), |e| e["factory_trigger_count"]["civilian"].clone())})),
        )
    }
    /// Own, held states with room: unexposed first, then infrastructure, then id; with the free
    /// shared slots of each.
    fn ranked_states(&self, pic: &Picture) -> Vec<(i64, bool, i64)> {
        let Some((_, read)) = &self.states else {
            return Vec::new();
        };
        let front: BTreeSet<i64> = pic
            .get("wars")
            .map(|w| {
                w["borders"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["hostile"] == json!(true))
                    .flat_map(|b| {
                        b["own_border_states"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                    })
                    .filter_map(|v| v.as_i64())
                    .collect()
            })
            .unwrap_or_default();
        let mut rows: Vec<(bool, i64, i64, i64)> = read["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["controller"] == r["owner"])
            .filter_map(|r| {
                let id = r["state_id"].as_i64()?;
                let free = r["slots"]["free"].as_i64().filter(|f| *f > 0)?;
                let infra = r["buildings"]["infrastructure"]
                    .as_i64()
                    .or(r["infrastructure_start"].as_i64())
                    .unwrap_or(0);
                Some((front.contains(&id), -infra, id, free))
            })
            .collect();
        rows.sort();
        rows.into_iter()
            .map(|(e, _, id, free)| (id, e, free))
            .collect()
    }
    /// The daily row of an owner that places nothing.
    fn quiet(&mut self, d: &mut Decision, hour: GameHour, why: String) {
        if self.told.is_none_or(|t| hour - t >= DAY) {
            self.told = Some(hour);
            d.records
                .push(json!({"kind": "hold", "by": "pool:construction",
                "chose": {"id": "civilian_factories"}, "why": why}));
        }
    }
}

impl Lane for ConstructionLane {
    fn name(&self) -> &'static str {
        "construction"
    }
    fn sections(&self) -> &[&'static str] {
        &["construction", "wars", "alerts"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        // every hour while factories may be idle: the economy read or the game's alert says
        self.gate.asking(pic.hour)
            || (self.gate.owns()
                && (pic.changed.contains("construction")
                    || self.idle() > 0
                    || alert_up(pic, CIV_ALERT)
                    || self.economy.is_none()
                    || self
                        .economy
                        .as_ref()
                        .is_some_and(|(at, _)| pic.hour - *at >= DAY)))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        if !self.gate.owns() {
            return out;
        }
        // both reads once a game day, and again when the queue moved
        let stale = |r: &Option<(GameHour, Value)>| {
            r.as_ref().is_none_or(|(at, _)| {
                pic.hour - *at >= DAY || (pic.changed.contains("construction") && *at < pic.hour)
            })
        };
        if stale(&self.economy) {
            out.push((ECONOMY.to_string(), json!({})));
        }
        if let Some(tag) = self.tag() {
            if (self.idle() > 0 || alert_up(pic, CIV_ALERT)) && stale(&self.states) {
                out.push((STATES.to_string(), room_args(&tag)));
            }
        }
        // the unlock of every refused building: once a game day while one is held
        let held = self.held_buildings();
        if !held.is_empty()
            && self
                .enabling
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY)
        {
            out.push((TECH_READ.to_string(), Self::enabling_args(&held)));
        }
        out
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
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "construction", pic.hour) {
            return d;
        }
        let own = self.economy.as_ref().map(|_| self.room(pic).0 > 0);
        d.records
            .extend(self.watch.see(pic, CIV_ALERT, "construction", true, own));
        let sig = Self::queue_sig(pic);
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((pic.hour, e.clone()));
        }
        if let Some(st) = self.tag().and_then(|t| pic.extra(STATES, &room_args(&t))) {
            self.states = Some((pic.hour, st.clone()));
        }
        for o in outcomes {
            // refused: the item is due again, unless the railway is already complete
            if let (Some(why), Some(item)) = (games_refusal(&o.result), self.plan_sent.get(&o.id)) {
                if !why.contains("railway_complete") {
                    self.plan_queued.remove(item);
                }
            }
            if let (Some(why), Some(key)) =
                (games_refusal(&o.result), self.sent.get(&o.id).cloned())
            {
                // the cause: the building's unlock when the read says it is not researched, else
                // the state's own row (its room, its owner) until it changes
                let cause = self.construction_cause(&key);
                d.records.push(self.refusals.refuse(
                    "pool:construction",
                    &key,
                    why,
                    exec_refusal::classify(why, cause),
                    pic.hour,
                ));
            }
            if !matches!(o.result, Result_::Pending) {
                self.waiting = None;
            }
        }
        let held = self.held_buildings();
        if let Some(r) = (!held.is_empty())
            .then(|| pic.extra(TECH_READ, &Self::enabling_args(&held)))
            .flatten()
        {
            self.enabling = Some((pic.hour, r.clone()));
        }
        // a refusal whose building's unlock reads not researched waits on that technology
        for key in self.refusals.keys().cloned().collect::<Vec<_>>() {
            let cause = self.construction_cause(&key);
            if matches!(cause, Cause::Missing(Need::Tech(_))) {
                d.records.extend(
                    self.refusals
                        .reclass("pool:construction", &key, cause, pic.hour),
                );
            }
        }
        let facts = ConstructionFacts {
            enabling: self.enabling.as_ref().map(|(_, r)| r),
            states: self.states.as_ref().map(|(_, r)| r),
        };
        d.records
            .extend(self.refusals.release("pool:construction", &facts, pic.hour));
        // the technologies refused buildings wait on, for the research lane
        let needs = self.refusals.tech_needs();
        let techs: Vec<String> = needs.iter().map(|(t, _)| t.clone()).collect();
        if techs != self.published {
            self.published = techs;
            d.writes.push(MemoryWrite {
                key: RESEARCH_NEEDS.into(),
                value: json!({"hour": pic.hour, "needs": needs.iter().map(|(t, k)| json!({"tech": t, "for": k})).collect::<Vec<_>>()}),
            });
        }
        d.records
            .extend(self.refusals.daily("pool:construction", pic.hour));
        if plan["construction"] == json!(false) {
            return d;
        }
        if self
            .waiting
            .is_some_and(|(at, was)| was == sig && pic.hour - at < DAY)
        {
            return d;
        }
        if self.economy.is_none() {
            self.quiet(
                &mut d,
                pic.hour,
                "no economy read yet (hoi4_economy did not answer)".into(),
            );
            return d;
        }
        let (idle, disagree) = self.room(pic);
        if let Some(inputs) =
            disagree.filter(|_| self.crosschecked.is_none_or(|t| pic.hour - t >= DAY))
        {
            self.crosschecked = Some(pic.hour);
            d.records.push(json!({"kind": "economy_crosscheck", "by": "pool:construction", "hour": pic.hour,
                "chose": {"id": "civilian_factories", "value": idle}, "inputs": inputs,
                "why": "the game's free_civilian_factories alert stands while the economy read shows no civilian factory idle: the game's own judgement wins, one more project goes in at a time until the alert clears"}));
        }
        if idle <= 0 {
            return d;
        }
        // the room is read before anything is placed (the read comes on the next picture)
        if self.states.is_none() {
            self.quiet(&mut d, pic.hour, format!("{idle} civilian factories idle; no state table read yet (hoi4_states did not answer)"));
            return d;
        }
        let at_war = pic
            .get("wars")
            .and_then(|w| w["enemies"].as_array().map(|a| !a.is_empty()))
            .unwrap_or(false);
        // the plan's construction rows are a prior (their building, count and preferred states,
        // a `when` judged like the tick's); what they cannot place goes to the default jobs by
        // value: no civilian factory stays free
        let (defaults, default_why) = owners::construction_default(plan, pic.hour, at_war);
        // the construction plan's due items first: their `when` holds, not queued yet, their state
        // named (an item with a path, a railway, stays with the tick's step); a `when` the core
        // cannot judge is UNKNOWN and the item waits
        let (mut jobs, mut row_why) = construction_plan_jobs(
            plan,
            &self.plan_queued,
            self.states.as_ref().map(|(_, r)| r),
            |w| plan_when(mem, w, pic.hour),
        );
        // the default judgment's building first when it is not the row's: a civilian row that no
        // longer pays back before the plan's targets goes after the military factories it names
        let default_first = defaults.first().map(|j| j["building"].clone());
        let mut late: Vec<Value> = Vec::new();
        for r in plan["construction"].as_array().into_iter().flatten() {
            let building = r["building"].as_str().unwrap_or("?");
            let job = json!({"building": r["building"], "count": r["count"], "states": r["states"],
                "fallback": r["fallback_any_own_state"] != json!(false), "row": true,
                "why": format!("the plan's construction row asks {building}")});
            match r
                .get("when")
                .filter(|w| !w.is_null())
                .map(|w| plan_when(mem, w, pic.hour))
            {
                Some(Some(false)) => row_why.push(format!("{building}: its when does not hold")),
                _ if owners::pays_back_too_late(default_first.as_ref(), building) => {
                    row_why.push(format!(
                        "{building} row after {}: {default_why}",
                        default_first
                            .as_ref()
                            .and_then(|b| b.as_str())
                            .unwrap_or("?")
                    ));
                    late.push(job);
                }
                _ => jobs.push(job),
            }
        }
        jobs.extend(defaults);
        jobs.extend(late);
        let why = if row_why.is_empty() {
            default_why.clone()
        } else {
            format!("{default_why}; rows not open: {}", row_why.join(", "))
        };
        let lines = (idle / 15 + 1).min(5) as usize;
        let states = self.ranked_states(pic);
        // an exposed state only when no unexposed state has room
        let calm_room = states.iter().any(|(_, exposed, _)| !exposed);
        let order: Vec<(i64, bool, i64)> = states
            .iter()
            .filter(|(_, exposed, _)| !*exposed || !calm_room)
            .copied()
            .collect();
        let mut used: BTreeSet<i64> = BTreeSet::new();
        let mut placed = 0;
        // the construction plan's railways first: they take a queue line, no state's slot
        for job in jobs.iter().filter(|j| j["rail"] == json!(true)) {
            if placed >= lines {
                break;
            }
            let item = job["item"].as_str().unwrap_or("?").to_string();
            let oid = format!("construction:rail:{item}");
            let mut o = Order::new(
                "construction",
                oid.clone(),
                "hoi4_railway_build",
                job["args"].clone(),
            );
            o.objects = vec![format!("railway:{item}")];
            o.cause = format!("{sig}:rail:{item}");
            o.facts = vec!["construction".into()];
            o.max_age = DAY;
            self.plan_queued.insert(item.clone());
            self.plan_sent.insert(oid, item.clone());
            d.records.push(json!({"kind": "choose", "by": "pool:construction",
                "chose": {"id": format!("railway:{item}"), "order": "hoi4_railway_build", "args": job["args"]},
                "why": format!("{}; {idle} civilian factories idle", job["why"].as_str().unwrap_or("?"))}));
            d.orders.push(o);
            placed += 1;
        }
        jobs.retain(|j| j["rail"] != json!(true));
        'jobs: for job in jobs.iter().cycle().take(jobs.len() * lines) {
            if placed >= lines {
                break;
            }
            let building = job["building"].as_str().unwrap_or("");
            // a row's own states first (in its order), the rest only when it allows any own state
            let preferred: Vec<i64> = job["states"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_i64())
                .collect();
            let mut job_order: Vec<(i64, bool, i64)> = preferred
                .iter()
                .filter_map(|p| order.iter().find(|s| s.0 == *p).copied())
                .collect();
            if preferred.is_empty() || job["fallback"] != json!(false) {
                job_order.extend(order.iter().filter(|s| !preferred.contains(&s.0)).copied());
            }
            let source = job["why"]
                .as_str()
                .map_or_else(|| format!("by value: {why}"), str::to_string);
            for (id, exposed, free) in &job_order {
                let key = format!("{building}:{id}");
                // one order per state an hour (its count carries the rest)
                if self.refusals.is_held(&key)
                    || self.waits_on_tech(building).is_some()
                    || used.contains(id)
                {
                    continue;
                }
                if !self.refusals.may_send(&key) {
                    continue;
                }
                let count = match job["item"].as_str() {
                    Some(_) => (*free).min(job["count"].as_i64().unwrap_or(1)).max(1),
                    None => (*free)
                        .min(job["count"].as_i64().unwrap_or(2).max(lines as i64))
                        .max(1),
                };
                used.insert(*id);
                let oid = format!("construction:{id}:{building}");
                if let Some(item) = job["item"].as_str() {
                    self.plan_queued.insert(item.to_string());
                    self.plan_sent.insert(oid.clone(), item.to_string());
                }
                let mut o = Order::new(
                    "construction",
                    oid.clone(),
                    "hoi4_construction_add",
                    json!({"building": building, "state_id": id, "count": count}),
                );
                o.objects = vec![format!("state:{id}:{building}")];
                o.cause = format!("{sig}:{key}");
                o.facts = vec!["construction".into()];
                o.max_age = DAY;
                self.sent.insert(oid, key.clone());
                d.records.push(json!({"kind": "choose", "by": "pool:construction",
                    "chose": {"id": key, "objects": [format!("state:{id}")], "order": "hoi4_construction_add", "count": count},
                    "why": format!("{source}; {idle} civilian factories idle; state {id}: {}, infrastructure rank {}, {free} free slots",
                        if *exposed { "on a hostile border (no other state has room)" } else { "not exposed" },
                        states.iter().position(|s| s.0 == *id).unwrap_or(0) + 1)}));
                d.orders.push(o);
                placed += 1;
                continue 'jobs;
            }
        }
        if placed > 0 {
            self.waiting = Some((pic.hour, sig));
        } else {
            self.quiet(&mut d, pic.hour, format!("{idle} civilian factories idle and no own state with room whose refusal has cleared ({} states with room read)", states.len()));
        }
        d
    }
}

/// The construction plan's due items as jobs of the core construction lane, in the plan's order
/// (its `priority: top` first): `when` holds (`when_holds`: Some(true)), not queued yet, a state
/// named. The second list names what waits: an item whose `when` the core cannot judge (UNKNOWN,
/// counted against building it) or one with no state (a railway's path stays with the tick).
/// Already queued or built is read from the game, not only remembered (a restart forgets): a
/// factory item, the j-th of its building in its state by the plan's order, is done when the
/// state's read buildings plus its queued slots reach its start factories plus j
/// (`states`: the own states read); a read without the start factories is UNKNOWN and the item
/// waits. Pure.
pub fn construction_plan_jobs(
    plan: &Value,
    queued: &HashSet<String>,
    states: Option<&Value>,
    when_holds: impl Fn(&Value) -> Option<bool>,
) -> (Vec<Value>, Vec<String>) {
    let mut items: Vec<&Value> = plan["construction_plan"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    items.sort_by_key(|i| {
        (
            i["priority"] != json!("top"),
            i["order"].as_i64().unwrap_or(i64::MAX),
        )
    });
    let mut jobs = Vec::new();
    let mut waits = Vec::new();
    let kind_of = |b: &str| match b {
        "industrial_complex" => Some("civilian"),
        "arms_factory" => Some("military"),
        "dockyard" => Some("naval"),
        _ => None,
    };
    // the plan's items of each (building, state) so far, in its order: an item's rank j
    let mut seen: HashMap<(String, i64), i64> = HashMap::new();
    for item in items {
        let key = item["id"].as_str().map_or_else(
            || format!("order:{}", item["order"].as_i64().unwrap_or(-1)),
            str::to_string,
        );
        let building = item["building"].as_str().unwrap_or("?");
        // a railway names a path or its two states: the core lays it (the own node nearest its
        // start when the start is not one, as the tick did); a leg item lays the own part once
        if item["state"].as_i64().filter(|s| *s > 0).is_none()
            && matches!(building, "rail_way" | "railway")
        {
            if queued.contains(&key) {
                continue;
            }
            let path: Vec<i64> = item["path"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect();
            let mut a = json!({"from_nearest_node": true});
            if item["legs"] == json!(true) {
                a["leg"] = json!(true);
            }
            if let (Some(f), Some(t)) = (path.first(), path.last()) {
                a["from_province"] = json!(f);
                a["to_province"] = json!(t);
            } else {
                for k in ["from_state", "to_state"] {
                    if let Some(s) = item[k].as_i64().filter(|s| *s > 0) {
                        a[k] = json!(s);
                    }
                }
            }
            if a.get("to_province").is_none() && a.get("to_state").is_none() {
                waits.push(format!(
                    "{key}: the railway names no target (no path, no to_state)"
                ));
                continue;
            }
            match when_holds(&item["when"]) {
                Some(true) => jobs.push(json!({"rail": true, "item": key, "args": a,
                    "why": format!("the construction plan's item {key} (railway, due: {})", item["when"])})),
                Some(false) => {}
                None => waits.push(format!("{key}: its when is UNKNOWN to the core")),
            }
            continue;
        }
        let Some(state) = item["state"].as_i64().filter(|s| *s > 0) else {
            continue;
        };
        let j = {
            let e = seen.entry((building.to_string(), state)).or_insert(0);
            *e += item["count"].as_i64().unwrap_or(1).max(1);
            *e
        };
        if queued.contains(&key) {
            continue;
        }
        let row = states
            .and_then(|r| r["states"].as_array())
            .and_then(|a| a.iter().find(|r| r["state_id"] == json!(state)));
        if let (Some(kind), Some(row)) = (kind_of(building), row) {
            let have = row["buildings"][building].as_i64().unwrap_or(0)
                + row["slots"]["queued"].as_i64().unwrap_or(0);
            match row["factories_start"][kind].as_i64() {
                Some(start) if have >= start + j => continue,
                Some(_) => {}
                None => {
                    waits.push(format!("{key}: the start {kind} factories of state {state} are UNKNOWN (built or queued cannot be read)"));
                    continue;
                }
            }
        }
        match when_holds(&item["when"]) {
            Some(true) => jobs.push(json!({"building": building, "count": item["count"].as_i64().unwrap_or(1), "states": [state],
                "fallback": false, "row": true, "item": key,
                "why": format!("the construction plan's item {key} ({building} in state {state}, due: {})", item["when"])})),
            Some(false) => {}
            None => waits.push(format!("{key}: its when is UNKNOWN to the core")),
        }
    }
    (jobs, waits)
}

// ---------------------------------------------------------------------------------------------
// Dockyards

const DOCK_ALERT: &str = "free_dockyards";
const NAVAL_OPTIONS: &str = "hoi4_naval_production_options";
const CONVOYS: &str = "hoi4_convoys";

/// Idle dockyards (the economy's naval factories less every naval line's requested ones) go to
/// what the fleet lacks, in this order: convoys when the free convoys are below the plan's floor
/// (`manage.convoys_free`, a tenth of the stock or of the need) or the need passes the stock; the
/// ship families of the plan's `navy.programme` whose `when` holds; then, so no dockyard stays
/// free, convoys (trade, supply over sea and every landing draw on them). Within that order the
/// tick's own dockyard decision places them (a family's line to its number, a missing family's
/// line of the newest offered design, lines up to the game's cap). A refused family rests until
/// the lines change. The core owns the pool when the plan has no production rows.
#[derive(Default)]
pub struct DockyardsLane {
    economy: Option<(GameHour, Value)>,
    options: Option<(GameHour, Vec<crate::plan_run::Offered>)>,
    convoys: Option<(GameHour, Value)>,
    /// family -> production signature a refusal of it was taken at
    resting: HashMap<String, u64>,
    /// families the ownership gate refused: not sent again (one fault row), they wait for the
    /// plan's facts to change rather than for the lines to
    barred: HashSet<String>,
    sent: HashMap<String, String>,
    waiting: Option<(GameHour, u64)>,
    told: Option<GameHour>,
    gate: Gate,
    watch: IdleWatch,
}

impl DockyardsLane {
    fn lines(pic: &Picture) -> Vec<(i64, String, i64)> {
        pic.get("production")
            .and_then(|p| p["lines"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|l| l["line_kind"] == json!("naval"))
            .filter_map(|l| {
                Some((
                    l["entry_index"].as_i64()?,
                    l["equipment_id"].as_str()?.to_string(),
                    l["factory_counters"]["requested_factories_raw_signed"]
                        .as_i64()
                        .unwrap_or(0),
                ))
            })
            .collect()
    }
    fn idle(&self, pic: &Picture) -> Option<i64> {
        let total = self.economy.as_ref()?.1["factory_trigger_count"]["naval"].as_i64()?;
        Some(total - Self::lines(pic).iter().map(|l| l.2).sum::<i64>())
    }
    fn quiet(&mut self, d: &mut Decision, hour: GameHour, why: String) {
        if self.told.is_none_or(|t| hour - t >= DAY) {
            self.told = Some(hour);
            d.records.push(json!({"kind": "hold", "by": "pool:dockyards", "chose": {"id": "dockyards"}, "why": why}));
        }
    }
    /// Whether the convoys are short (free below the floor, or the need above the stock), with
    /// the numbers; None when the convoy read is missing.
    fn convoys_short(&self, plan: &Value) -> Option<(bool, String)> {
        let c = &self.convoys.as_ref()?.1["convoys"];
        let (total, free) = (c["total"].as_f64()?, c["free"].as_f64()?);
        let needed = c["needed"].as_f64().unwrap_or(0.0);
        let share = plan["manage"]["convoys_free"].as_f64().unwrap_or(0.1);
        let floor = share * total.max(needed);
        Some((free < floor || needed > total,
            format!("{free:.0} free of {total:.0} convoys, {needed:.0} needed, floor {floor:.0} ({share} of the stock or the need)")))
    }
}

impl Lane for DockyardsLane {
    fn name(&self) -> &'static str {
        "dockyards"
    }
    fn sections(&self) -> &[&'static str] {
        &["production", "alerts"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.gate.asking(pic.hour)
            || (self.gate.owns()
                && (pic.changed.contains("production")
                    || self
                        .economy
                        .as_ref()
                        .is_none_or(|(at, _)| pic.hour - *at >= DAY)
                    || self.idle(pic).is_some_and(|i| i > 0)
                    || alert_up(pic, DOCK_ALERT)))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        if !self.gate.owns() {
            return out;
        }
        let stale = |at: Option<GameHour>| at.is_none_or(|at| pic.hour - at >= DAY);
        if stale(self.economy.as_ref().map(|e| e.0)) || pic.changed.contains("production") {
            out.push((ECONOMY.to_string(), json!({})));
        }
        if self.idle(pic).is_some_and(|i| i > 0) {
            if stale(self.options.as_ref().map(|o| o.0)) {
                out.push((NAVAL_OPTIONS.to_string(), json!({})));
            }
            if stale(self.convoys.as_ref().map(|c| c.0)) {
                out.push((CONVOYS.to_string(), json!({})));
            }
        }
        out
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
        if !self.gate.set(plan, "dockyards", pic.hour) {
            return d;
        }
        let h = pic.hour;
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((h, e.clone()));
        }
        if let Some(o) = pic.extra(NAVAL_OPTIONS, &json!({})) {
            let offered = o["designs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| d["equipment"].as_str().is_some_and(|e| !e.is_empty()))
                .map(|d| crate::plan_run::Offered {
                    equipment: d["equipment"].as_str().unwrap_or("").to_string(),
                    design: d["design_id"].as_i64(),
                    name: d["name"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            self.options = Some((h, offered));
        }
        if let Some(c) = pic.extra(CONVOYS, &json!({})) {
            self.convoys = Some((h, c.clone()));
        }
        let own = self.idle(pic).map(|i| i > 0);
        d.records
            .extend(self.watch.see(pic, DOCK_ALERT, "dockyards", true, own));
        let sig = pic.sections.get("production").map_or(0, |s| s.counter);
        for o in outcomes {
            if let Some(fam) = self.sent.get(&o.id) {
                if matches!(&o.result, Result_::Refused(w) if w.starts_with("ownership_violation"))
                {
                    if self.barred.insert(fam.clone()) {
                        d.records.push(json!({"kind": "hold", "by": "pool:dockyards", "chose": {"id": fam},
                            "why": format!("the ownership gate refused it ({}): {fam} is not sent again until the plan's facts change", games_refusal(&o.result).unwrap_or(""))}));
                    }
                } else if let Some(why) = games_refusal(&o.result) {
                    self.resting.insert(fam.clone(), sig);
                    d.records.push(json!({"kind": "hold", "by": "pool:dockyards", "chose": {"id": fam},
                        "why": format!("the game did not take it ({why}): {fam} rests until the lines change")}));
                }
            }
            if !matches!(o.result, Result_::Pending) {
                self.waiting = None;
            }
        }
        self.resting.retain(|_, at| *at == sig);
        if self
            .waiting
            .is_some_and(|(at, was)| was == sig && h - at < DAY)
        {
            return d;
        }
        let Some(idle) = self.idle(pic) else {
            self.quiet(
                &mut d,
                h,
                "no economy read yet (hoi4_economy): idle dockyards unknown".into(),
            );
            return d;
        };
        if idle <= 0 {
            return d;
        }
        let Some((_, offered)) = self.options.clone() else {
            self.quiet(&mut d, h, format!("{idle} idle dockyards; the buildable designs are not read yet ({NAVAL_OPTIONS})"));
            return d;
        };
        // what the fleet lacks, in order
        use crate::plan_run::DockWant;
        let mut wants: Vec<DockWant> = Vec::new();
        let short = self.convoys_short(plan);
        let convoy = |source: String| DockWant {
            family: "convoy".into(),
            target: None,
            design: None,
            source,
        };
        if let Some((true, why)) = &short {
            wants.push(convoy(format!("convoys short: {why}")));
        }
        // the plan's production rows of hulls that are due (their dockyards and design), as the
        // tick read them while it owned the pool; then the programme
        for w in crate::plan_run::production_hull_wants(plan, h) {
            if !wants.iter().any(|x| x.family == w.family) {
                wants.push(DockWant {
                    source: format!("the plan's production row ({})", w.source),
                    ..w
                });
            }
        }
        for e in plan["navy"]["programme"].as_array().into_iter().flatten() {
            if e.get("when")
                .filter(|w| !w.is_null())
                .is_some_and(|w| plan_when(mem, w, h) == Some(false))
            {
                continue;
            }
            let role = e["role"].as_str().unwrap_or("");
            let fams: Vec<String> = match e["equipment"].as_str() {
                Some(k) => vec![crate::plan_run::equipment_family(k).to_string()],
                None => crate::plan_run::role_families(role)
                    .iter()
                    .map(|f| f.to_string())
                    .collect(),
            };
            for fam in fams {
                if wants.iter().any(|w| w.family == fam) {
                    continue;
                }
                wants.push(DockWant {
                    family: fam,
                    target: e["dockyards"].as_i64(),
                    design: e["design"]
                        .as_str()
                        .map(String::from)
                        .or_else(|| e["design"].as_i64().map(|d| d.to_string())),
                    source: format!("the plan's naval programme ({role})"),
                });
            }
        }
        if !wants.iter().any(|w| w.family == "convoy") {
            wants.push(convoy(match &short {
                Some((_, why)) => format!("no dockyard stays free: convoys carry trade, supply over sea and landings ({why})"),
                None => "no dockyard stays free: convoys carry trade, supply over sea and landings (convoys unread)".into(),
            }));
        }
        let resting: HashSet<String> = self
            .resting
            .keys()
            .chain(self.barred.iter())
            .cloned()
            .collect();
        let lines = Self::lines(pic);
        let (act, skipped) =
            crate::plan_run::dockyard_decide(&lines, &wants, &offered, &resting, idle);
        let passed = if skipped.is_empty() {
            String::new()
        } else {
            format!(" (passed over: {})", skipped.join("; "))
        };
        let Some(act) = act else {
            // an idle dockyard-day is a fault, never a quiet hold: one row a game day
            if self.told.is_none_or(|t| h - t >= DAY) {
                self.told = Some(h);
                d.records.push(json!({"kind": "fault", "fault": "idle_dockyards", "by": "pool:dockyards",
                    "chose": {"id": "dockyards", "value": idle},
                    "why": format!("{idle} idle dockyards; no wanted family can take them{passed}; wanted: {}",
                        wants.iter().map(|w| format!("{} ({})", w.family, w.source)).collect::<Vec<_>>().join(", "))}));
            }
            return d;
        };
        let (o, what, fam) = match act {
            crate::plan_run::DockAct::Set(index, equipment, to) => {
                let id = format!("dockyards:{index}:{to}");
                let mut o = Order::new(
                    "dockyards",
                    id,
                    "hoi4_production_set",
                    json!({"line": index, "equipment": equipment, "factories": to}),
                );
                o.objects = vec![format!("line:{index}")];
                o.cause = format!("{sig}:{index}");
                let fam = crate::plan_run::equipment_family(&equipment).to_string();
                (
                    o,
                    format!("{equipment} line {index} -> {to} dockyards"),
                    fam,
                )
            }
            crate::plan_run::DockAct::Add(equipment, n, design) => {
                let id = format!("dockyards:add:{equipment}:{n}");
                let mut args = json!({"equipment": equipment, "factories": n});
                if let Some(dz) = design {
                    args["design"] = json!(dz);
                }
                let mut o = Order::new("dockyards", id, "hoi4_production_add", args);
                o.objects = vec![format!("equipment:{equipment}")];
                o.cause = format!("{sig}:add:{equipment}");
                let fam = crate::plan_run::equipment_family(&equipment).to_string();
                let of = design.map_or(String::new(), |dz| format!(" (design {dz})"));
                (
                    o,
                    format!("a new {equipment} line{of} with {n} dockyards"),
                    fam,
                )
            }
        };
        let source = wants
            .iter()
            .find(|w| w.family == fam)
            .map_or(String::new(), |w| w.source.clone());
        self.sent.insert(o.id.clone(), fam.clone());
        self.waiting = Some((h, sig));
        d.records
            .push(json!({"kind": "choose", "by": "pool:dockyards",
            "chose": {"id": fam, "objects": o.objects, "order": o.tool},
            "why": format!("{idle} idle dockyards: {what}: {source}{passed}")}));
        d.orders.push(o);
        d
    }
}

// ---------------------------------------------------------------------------------------------
// Military factories

/// Idle military factories (the economy's military factories less every military line's
/// requested ones) go to what the divisions lack ([`factory_needs`]): the fielded divisions'
/// shortfall plus what the queued training lines still draw, less the stock (a lacking equipment
/// no line makes gets a new line), then a stock a war drains; what no need takes goes to the
/// running line at the highest efficiency: never a free factory. A line the game refused is held
/// until the production section changes. The plan's production rows are prior needs
/// ([`row_needs`]), after what the divisions lack now. With no factory idle, factories move to a
/// lacking equipment only from an overstocked line and only when the move pays its efficiency loss
/// ([`move_pays`]): the one line rule, so no line flips. A raise is judged by what it added
/// ([`raise_flat`]): a line whose output did not rise with its new factories is capped at its
/// factories before the raise (a `line_output_flat` fault with the cause read), gives the rest
/// back and the next need takes the factories, until its cause reads clear. The core owns the
/// pool, rows or not; the tick's plan-line, stockpile, balance and train-line rules write no line.
#[derive(Default)]
pub struct FactoriesLane {
    economy: Option<(GameHour, Value)>,
    /// the own resources read (hoi4_resources) and its hour: the cause of a flat line
    resources: Option<(GameHour, Value)>,
    /// archetype -> (factories, output a day, efficiency, hour) before factories were raised on it
    raised: HashMap<String, (LineState, GameHour)>,
    /// archetype -> its cap: (the state before the raise that added nothing, the cause read)
    capped: HashMap<String, (LineState, FlatCause)>,
    held: HashMap<i64, u64>,
    /// archetype -> production signature its new line was refused at
    held_new: HashMap<String, u64>,
    sent: HashMap<String, i64>,
    /// order id -> archetype of a new line
    added: HashMap<String, String>,
    waiting: Option<(GameHour, u64)>,
    /// the own designs read (hoi4_designs, with stats and lineage) and its hour: a new line names
    /// its design, a line moves to a better researched one when it pays (prodmix)
    designs: Option<(GameHour, Value)>,
    /// what each line builds and the factories its need asks (prodmix)
    mix: prodmix::MixState,
    gate: Gate,
    watch: IdleWatch,
    /// line index -> the hour factories were moved onto it (no donor inside its ramp)
    moved_at: HashMap<i64, GameHour>,
    /// the production signature and hour a move was last judged at (judged again when the lines
    /// change or a game day has passed: the stocks move every day)
    move_judged: Option<(u64, GameHour)>,
    /// archetype -> the hour its overstock fault row was last written (one a day)
    overstock_fault_at: HashMap<String, GameHour>,
    /// THE OPERATIONS' SHORTFALL (theatre's supply picture, read once a game day): what the
    /// fighting armies lack; a named archetype is served first and its line is never a donor
    /// while its stock is under that need
    ops: Option<(GameHour, OpsShortfall)>,
    /// archetype -> (game day, answer) of its last shortfall_answer row: one row a game day per
    /// item, again the same day only when the answer changes
    answered: HashMap<String, (GameHour, String)>,
    /// BEFORE THE WAR (theatre's `before_war`, read with `ops`): the trucks the war's forces take
    /// by the plan's next declaration, the dated demand the factories meet before it
    before: Option<(GameHour, OpsShortfall)>,
    /// the game day of the last `prewar_demand` row (one a day)
    dated_day: GameHour,
    /// archetype -> what says another pool builds it (a line of it the game keeps as a naval
    /// line, or the game's naval production window offering it): never a need of this pool
    elsewhere: BTreeMap<String, String>,
    /// the game day of the last `other_pool` row (one a day)
    elsewhere_day: GameHour,
}

/// A military line: (index, equipment, factories, efficiency).
type MilLine = (i64, String, i64, f64);

/// The own designs read a new production line names its design from.
const DESIGNS: &str = "hoi4_designs";
/// The own resources read: what a line that stops adding output lacks.
const RESOURCES: &str = "hoi4_resources";

/// An equipment's lines as one: (factories, output a day, efficiency as a fraction).
pub type LineState = (f64, f64, f64);

/// Why a raise added no output: the resources read short, the efficiency of the new factories,
/// or nothing read explains it (UNKNOWN: it counts against raising the line again).
#[derive(Clone, Debug, PartialEq)]
pub enum FlatCause {
    Resources(Vec<String>),
    Efficiency,
    Unknown(String),
}

impl FlatCause {
    fn text(&self) -> String {
        match self {
            FlatCause::Resources(r) => format!("resource shortage: {}", r.join(", ")),
            FlatCause::Efficiency => "the efficiency of the new factories".into(),
            FlatCause::Unknown(w) => format!("UNKNOWN: {w}"),
        }
    }
    /// Whether the cause has cleared: the named resources read no longer short, the efficiency
    /// back at its level before the raise, or the output past its level before the raise.
    fn cleared(&self, before: &LineState, now: &LineState, resources: Option<&Value>) -> bool {
        match self {
            FlatCause::Resources(names) => resources.is_some_and(|r| {
                names
                    .iter()
                    .all(|n| r["resources"][n]["shortage"]["short"] == json!(false))
            }),
            FlatCause::Efficiency => now.2 >= before.2,
            FlatCause::Unknown(_) => now.1 > before.1,
        }
    }
}

/// The resources a resources read names short (sorted).
fn short_resources(resources: &Value) -> Vec<String> {
    let mut out: Vec<String> = resources["resources"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, r)| r["shortage"]["short"] == json!(true))
        .map(|(k, _)| k.clone())
        .collect();
    out.sort();
    out
}

/// A raise judged by what it added (pure): `before` the line's state when factories were raised,
/// `now` after at least one daily tick. None while the output rose (or no factory was added);
/// else why it did not: the resources read short first, then the efficiency (the output per
/// factory and efficiency point held, so the lower efficiency of the new factories explains it),
/// else UNKNOWN (no resources read, or nothing read explains it).
pub fn raise_flat(
    before: &LineState,
    now: &LineState,
    resources: Option<&Value>,
) -> Option<FlatCause> {
    if now.0 <= before.0 || now.1 > before.1 {
        return None;
    }
    let per_eff = |s: &LineState| (s.0 > 0.0 && s.2 > 0.0).then_some(s.1 / (s.0 * s.2));
    let short = resources.map(short_resources);
    Some(match (short, per_eff(before), per_eff(now)) {
        (Some(s), _, _) if !s.is_empty() => FlatCause::Resources(s),
        (_, Some(b), Some(n)) if now.2 < before.2 && n >= b => FlatCause::Efficiency,
        (None, _, _) => FlatCause::Unknown("the resources were not read".into()),
        _ => FlatCause::Unknown(
            "no resource reads short and the efficiency does not explain it".into(),
        ),
    })
}

/// An equipment's lines as one (factories, output a day, efficiency): the stock row's factories
/// and output, the lines' efficiency weighted by their factories. Pure.
fn line_state(a: &str, rows: &[Value], lines: &[MilLine]) -> Option<LineState> {
    let eff = |e: f64| if e > 1.0 { e / 100.0 } else { e };
    let mine: Vec<&MilLine> = lines.iter().filter(|l| archetype_of(&l.1) == a).collect();
    let have: i64 = mine.iter().map(|l| l.2).sum();
    let row = rows.iter().find(|r| {
        r["archetype"]
            .as_str()
            .is_some_and(|x| archetype_of(x) == a)
    });
    let factories = row
        .and_then(|r| r["factories"].as_f64())
        .unwrap_or(have as f64);
    let made = row
        .and_then(|r| r["produced_per_day"].as_f64())
        .unwrap_or(0.0);
    let e = if have > 0 {
        mine.iter().map(|l| l.2 as f64 * eff(l.3)).sum::<f64>() / have as f64
    } else {
        0.0
    };
    Some((factories, made, e))
}

impl FactoriesLane {
    /// The nearest existing own design of an equipment kind (its chassis or base type): one
    /// already on a line first, then the newest; never an obsolete one. A line added with it goes
    /// by the module's command (a kind with several designs and none named has no route there).
    fn design_for(designs: &Value, archetype: &str) -> Option<i64> {
        // never an older tier while a newer researched type of the kind exists; the best
        // quality per build cost among the rest
        if let Some(id) = prodmix::new_line_design(designs, archetype_of(archetype)) {
            return Some(id);
        }
        let base = archetype
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .trim_end_matches('_');
        designs["designs"]
            .as_array()?
            .iter()
            .filter(|d| d["obsolete"] != json!(true))
            .filter(|d| {
                let t = d["hull_or_chassis"].as_str().unwrap_or("");
                let tb = t
                    .trim_end_matches(|c: char| c.is_ascii_digit())
                    .trim_end_matches('_');
                !t.is_empty() && (t == archetype || tb == base)
            })
            .max_by_key(|d| {
                let used = d["production_lines"]
                    .as_array()
                    .is_some_and(|l| !l.is_empty());
                (used, d["design_id"].as_i64().unwrap_or(0))
            })
            .and_then(|d| d["design_id"].as_i64())
    }

    fn lines(pic: &Picture) -> Vec<(i64, String, i64, f64)> {
        pic.get("production")
            .and_then(|p| p["lines"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|l| l["line_kind"] == json!("military"))
            .filter_map(|l| {
                Some((
                    l["entry_index"].as_i64()?,
                    l["equipment_id"].as_str()?.to_string(),
                    l["factory_counters"]["requested_factories_raw_signed"]
                        .as_i64()
                        .unwrap_or(0),
                    l["output"]["efficiency"].as_f64().unwrap_or(0.0),
                ))
            })
            .collect()
    }
    fn idle(&self, pic: &Picture) -> i64 {
        let total = self.economy.as_ref().map_or(0, |(_, e)| {
            e["factory_trigger_count"]["military"].as_i64().unwrap_or(0)
        });
        total - Self::lines(pic).iter().map(|l| l.2).sum::<i64>()
    }

    /// No factory idle and an equipment the divisions lack (rank 0 or 1): factories move by
    /// marginal need to the shortage its line takes longest to cover (what nothing makes first),
    /// from the overstocked line no need names (its stock covers more than
    /// `production_rules.donor_cover_days` of its own output, nothing drains it) or from a needed
    /// line that covers its own deficits and queued draws sooner ([`needed_donor_gives`]: down to
    /// the balance of the two waits, within `draw_cover_days`), only when the move pays its
    /// efficiency loss ([`move_pays`]); a line that just received factories is no donor inside
    /// its ramp. Judged on every change of the lines and once a game day, a row either way; a
    /// stock past `horizon_days` while the shortage stands is a fault row.
    #[allow(clippy::too_many_arguments)]
    fn move_step(
        &mut self,
        d: &mut Decision,
        pic: &Picture,
        plan: &Value,
        needs: &[FactoryNeed],
        lines: &[(i64, String, i64, f64)],
        rows: &[Value],
        sig: u64,
        ops: &OpsShortfall,
    ) {
        // the target: what nothing makes yet, else the shortage its line takes longest to cover
        // (the equipment that holds training and reinforcement back longest)
        // the plan's production rows and the force goal (rank 2) are targets when nothing lacks now
        let urgent = needs.iter().any(|n| n.rank <= 1);
        let Some(target) = needs
            .iter()
            .filter(|n| n.rank <= 1 || (!urgent && n.rank == 2))
            .min_by(|a, b| {
                let later = |n: &FactoryNeed| !ops.named().contains(archetype_of(&n.archetype));
                // among what the operations lack: what a factory-day buys them first (ops_value)
                let value = |n: &FactoryNeed| ops_value(n, ops).unwrap_or(f64::NEG_INFINITY);
                a.rank
                    .cmp(&b.rank)
                    .then(later(a).cmp(&later(b)))
                    .then(value(b).total_cmp(&value(a)))
                    .then(need_cover_days(b, rows).total_cmp(&need_cover_days(a, rows)))
            })
        else {
            return;
        };
        if self
            .move_judged
            .is_some_and(|(s, at)| s == sig && pic.hour - at < DAY)
        {
            return;
        }
        self.move_judged = Some((sig, pic.hour));
        let rules = &plan["production_rules"];
        let cover_floor = rules["donor_cover_days"].as_f64().unwrap_or(180.0);
        let draw_cover = rules["draw_cover_days"]
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.0);
        let horizon = rules["horizon_days"].as_f64().unwrap_or(180.0);
        let ramp = (rules["ramp_days"].as_f64().unwrap_or(90.0) * 24.0) as GameHour;
        let eff = |e: f64| if e > 1.0 { e / 100.0 } else { e };
        self.moved_at.retain(|_, at| pic.hour - *at < ramp);
        let target_days = need_cover_days(target, rows);
        // the target's lack in factory-days and its factories now (the balance of a needed donor)
        let target_fd = target.factory_days;
        let target_have = target.line.as_ref().map_or(0, |t| t.2);
        // (slack in days, line, the most factories it gives, why it gives)
        let mut donors: Vec<(f64, &MilLine, i64, String)> = Vec::new();
        let mut rejected: Vec<Value> = Vec::new();
        let mut overstocked: Vec<(String, f64, f64)> = Vec::new();
        for l in lines.iter().filter(|l| l.2 > 1) {
            let a = archetype_of(&l.1);
            if a == archetype_of(&target.archetype) {
                continue;
            }
            let Some(st) = rows.iter().find(|x| {
                x["archetype"]
                    .as_str()
                    .is_some_and(|x| archetype_of(x) == a)
            }) else {
                continue;
            };
            let made = st["produced_per_day"].as_f64().unwrap_or(0.0);
            let stock = st["stockpile"].as_f64().unwrap_or(0.0);
            let cover = stock / made.max(1e-6);
            let drains = st["net_per_day"].as_f64().unwrap_or(0.0) < 0.0;
            let need = needs.iter().find(|n| archetype_of(&n.archetype) == a);
            if need.is_none() && !drains && cover > horizon {
                overstocked.push((a.to_string(), stock, cover));
            }
            if let Some(((f0, _, _), cause)) = self.capped.get(a) {
                let k = l.2 - (*f0 as i64).max(1);
                if k >= 1 && !self.held.contains_key(&l.0) {
                    donors.push((f64::INFINITY, l, k, format!("{a}'s output did not rise with its last factories ({}): capped at {f0:.0}", cause.text())));
                    continue;
                }
            }
            let ops_need = ops.need_of(a);
            // the plan's standing demand on it: only the factories above it may go
            let floor = row_floor(plan, pic.hour, a);
            let have_a: i64 = lines
                .iter()
                .filter(|x| archetype_of(&x.1) == a)
                .map(|x| x.2)
                .sum();
            let above = floor.map_or(i64::MAX, |f| have_a - f);
            let why = if self.held.contains_key(&l.0) {
                Err("the game refused its line".to_string())
            } else if above <= 0 {
                Err(format!("the plan's production row still asks {} factories on {a}, its lines hold {have_a}: the line is adjusted, never emptied while it is wanted", floor.unwrap_or(0)))
            } else if ops_need > 0.0 && stock < ops_need {
                // never cut what the running operations lack: its stock is under their need
                Err(format!("the running operations lack it: {ops_need:.0} needed by {} fighting armies, stock {stock:.0}", ops.armies.len()))
            } else if self.moved_at.contains_key(&l.0) {
                Err("received factories inside its ramp".to_string())
            } else if let Some(n) = need {
                // a needed line still gives while its stock and output cover its deficits and
                // queued draws sooner than the target's: factories go to the longer wait
                match needed_donor_gives(n, l.2, made, drains, target_fd, target_have, draw_cover) {
                    Ok((k, days)) => {
                        let slack = draw_cover.unwrap_or(target_days).min(1e9) - days;
                        donors.push((slack, l, k.min(above), format!("{a} covers its deficits and queued draws in {days:.0} days, {target_days:.0} for {}", target.archetype)));
                        continue;
                    }
                    Err(w) => Err(w.to_string()),
                }
            } else if st["fielded_short"].as_f64().unwrap_or(0.0) > 0.0 || drains {
                Err("its stock is short or drains".to_string())
            } else if let Some((slack, k, w)) = Self::need_surplus(
                st,
                &self.mix.draw,
                &self.mix.goal,
                if self.mix.horizon > 0.0 {
                    self.mix.horizon
                } else {
                    horizon
                },
                have_a,
            ) {
                // a kind above what its need over the horizon asks gives the surplus
                donors.push((slack, l, k.min(l.2 - 1).min(above), w));
                continue;
            } else if cover <= cover_floor {
                Err(format!(
                    "its stock covers {cover:.0} days, under {cover_floor:.0}"
                ))
            } else {
                Ok(())
            };
            match why {
                Err(w) => {
                    rejected.push(json!({"id": format!("line:{}", l.0), "value": cover, "why": w}))
                }
                Ok(()) => donors.push((
                    cover,
                    l,
                    (l.2 - 1).min(above),
                    format!("stock covers {cover:.0} days"),
                )),
            }
        }
        donors.sort_by(|a, b| b.0.total_cmp(&a.0));
        let Some((_, from, most, gives)) = donors.first().cloned() else {
            d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": target.archetype},
                "why": format!("no military factory idle; {}: no line is overstocked enough to give factories", target.why),
                "rejected": rejected}));
            self.overstock_faults(d, pic.hour, target, &overstocked);
            return;
        };
        let asked = target
            .want
            .or_else(|| target.factory_days.map(|fd| (fd / horizon).ceil() as i64))
            .unwrap_or(from.2 - 1);
        let n = asked.clamp(1, most.clamp(1, from.2 - 1));
        let to_eff = target
            .line
            .as_ref()
            .and_then(|t| lines.iter().find(|l| l.0 == t.0))
            .map(|l| eff(l.3));
        let (pays, gain, loss) = move_pays(plan, n, eff(from.3), to_eff, target.factory_days);
        for (c, l, _, _) in donors.iter().skip(1) {
            rejected.push(json!({"id": format!("line:{}", l.0), "value": c, "why": "a smaller surplus than the donor chosen"}));
        }
        if !pays {
            rejected.push(json!({"id": format!("move:{}->{}", from.0, target.archetype), "value": gain - loss,
                "why": format!("moving {n} factories delivers {gain:.0} factory-days against {loss:.0} lost to efficiency: under the margin")}));
            d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": format!("line:{}", from.0), "value": 0.0},
                "why": format!("no military factory idle; {}: the move does not pay its efficiency loss, the lines stay", target.why),
                "rejected": rejected}));
            self.overstock_faults(d, pic.hour, target, &overstocked);
            return;
        }
        let set = |index: i64, equipment: &str, count: i64| {
            let id = format!("factories:{index}:{count}");
            let mut o = Order::new(
                "factories",
                id,
                "hoi4_production_set",
                json!({"line": index, "equipment": equipment, "factories": count}),
            );
            o.objects = vec![format!("line:{index}")];
            o.cause = format!("{sig}:move:{index}");
            o.facts = vec!["production".into()];
            o.max_age = DAY;
            o
        };
        let down = set(from.0, &from.1, from.2 - n);
        self.sent.insert(down.id.clone(), from.0);
        d.orders.push(down);
        let up = match &target.line {
            Some((index, equipment, have)) => {
                self.moved_at.insert(*index, pic.hour);
                let o = set(*index, equipment, have + n);
                self.sent.insert(o.id.clone(), *index);
                o
            }
            None => {
                let id = format!("factories:add:{}:{n}", target.archetype);
                let mut args = json!({"equipment": target.archetype, "factories": n});
                if let Some((id, t)) = self.designs.as_ref().and_then(|(_, r)| {
                    Self::design_for(r, &target.archetype).map(|id| (id, prodmix::type_of(r, id)))
                }) {
                    args["design"] = json!(id);
                    if let Some(t) = t {
                        args["equipment"] = json!(t);
                    }
                }
                let mut o = Order::new("factories", id.clone(), "hoi4_production_add", args);
                o.objects = vec![format!("equipment:{}", target.archetype)];
                o.cause = format!("{sig}:add:{}", target.archetype);
                o.facts = vec!["production".into()];
                o.max_age = DAY;
                self.added.insert(id, target.archetype.clone());
                o
            }
        };
        d.orders.push(up);
        self.waiting = Some((pic.hour, sig));
        d.records.push(json!({"kind": "choose", "by": "pool:factories",
            "chose": {"id": format!("move:{}->{}", from.0, target.archetype), "value": gain - loss,
                      "objects": d.orders.iter().flat_map(|o| o.objects.clone()).collect::<Vec<_>>()},
            "why": format!("no military factory idle; {}: {n} factories from line {} ({}, {gives}) deliver {gain:.0} factory-days against {loss:.0} lost to efficiency",
                target.why, from.0, from.1),
            "rejected": rejected}));
    }

    /// A stock that grows past `horizon_days` of its own output while another equipment is short
    /// and no factory moved: one fault row a game day per equipment.
    fn overstock_faults(
        &mut self,
        d: &mut Decision,
        hour: GameHour,
        target: &FactoryNeed,
        over: &[(String, f64, f64)],
    ) {
        for (a, stock, cover) in over {
            if self
                .overstock_fault_at
                .get(a)
                .is_some_and(|at| hour - *at < DAY)
            {
                continue;
            }
            self.overstock_fault_at.insert(a.clone(), hour);
            d.records.push(json!({"kind": "fault", "fault": "stock_past_horizon", "by": "pool:factories",
                "chose": {"id": a, "value": cover},
                "why": format!("{a} stock {stock:.0} covers {cover:.0} days of its output while {} is short ({}) and no factory moved",
                    target.archetype, target.why)}));
        }
    }
}

impl Lane for FactoriesLane {
    fn name(&self) -> &'static str {
        "factories"
    }
    fn sections(&self) -> &[&'static str] {
        &["production", "stockpile", "alerts"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.gate.asking(pic.hour)
            || (self.gate.owns()
                && (pic.changed.contains("production")
                    || self
                        .economy
                        .as_ref()
                        .is_none_or(|(at, _)| pic.hour - *at >= DAY)
                    || self.idle(pic) > 0
                    || alert_up(pic, MIL_ALERT)))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        if self.gate.owns()
            && self
                .economy
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY || pic.changed.contains("production"))
        {
            let mut v = vec![(ECONOMY.to_string(), json!({}))];
            if self
                .designs
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY)
            {
                v.push((DESIGNS.to_string(), json!({"detail": true})));
            }
            if self
                .resources
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY)
            {
                v.push((RESOURCES.to_string(), json!({})));
            }
            if self
                .ops
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY)
            {
                v.push((SUPPLY_READ.to_string(), supply_read_args()));
            }
            v
        } else {
            Vec::new()
        }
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
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "factories", pic.hour) {
            return d;
        }
        let own = self.economy.as_ref().map(|_| self.idle(pic) > 0);
        d.records
            .extend(self.watch.see(pic, MIL_ALERT, "factories", true, own));
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((pic.hour, e.clone()));
        }
        if let Some(r) = pic.extra(DESIGNS, &json!({"detail": true})) {
            self.designs = Some((pic.hour, r.clone()));
        }
        if let Some(r) = pic.extra(RESOURCES, &json!({})) {
            self.resources = Some((pic.hour, r.clone()));
        }
        // the military side's shortfall, a row a war bed counts (once a game day, a fresh read)
        if let Some(sp) = pic
            .extra(SUPPLY_READ, &supply_read_args())
            .and_then(SupplyPicture::of)
        {
            let ops = OpsShortfall::of(&sp);
            if !ops.armies.is_empty() {
                d.records.push(ops.row(pic.hour));
            }
            self.ops = Some((pic.hour, ops));
            self.before = Some((pic.hour, OpsShortfall::before_war(&sp)));
        }
        let sig = pic.sections.get("production").map_or(0, |s| s.counter);
        // a new line its route refused (no in-process route for it) waits for the lines to
        // change, like the game's refusal: never re-sent hourly
        for o in outcomes {
            if let (Some(why), Some(a)) = (due_again(&o.result), self.added.get(&o.id)) {
                if ROUTE_REFUSALS.iter().any(|c| why.contains(c)) {
                    self.held_new.insert(a.clone(), sig);
                    d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": a},
                        "why": format!("its route refused the new line ({why}): held until the lines change")}));
                }
            }
        }
        for o in outcomes {
            if let (Some(why), Some(line)) = (games_refusal(&o.result), self.sent.get(&o.id)) {
                self.held.insert(*line, sig);
                d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": format!("line:{line}")},
                    "why": format!("the game did not take it ({why}): held until the lines change")}));
            }
            if let (Some(why), Some(a)) = (games_refusal(&o.result), self.added.get(&o.id)) {
                self.held_new.insert(a.clone(), sig);
                d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": format!("equipment:{a}")},
                    "why": format!("the game did not take a new {a} line ({why}): held until the lines change")}));
            }
            if !matches!(o.result, Result_::Pending) {
                self.waiting = None;
            }
        }
        self.held.retain(|_, at| *at == sig);
        self.held_new.retain(|_, at| *at == sig);
        let mil_lines = Self::lines(pic);
        self.variant_outcomes(&mut d, pic, mem, &mil_lines, outcomes);
        if let Some((_, r)) = self.designs.as_mut() {
            prodmix::mark_invalid(r, &self.mix.invalid);
        }
        if self
            .waiting
            .is_some_and(|(at, was)| was == sig && pic.hour - at < DAY)
        {
            return d;
        }
        let idle = self.idle(pic);
        if self.economy.is_none() {
            return d;
        }
        let rows: Vec<Value> = pic
            .get("stockpile")
            .and_then(|s| s["equipment"].as_array().cloned())
            .unwrap_or_default();
        let row = mem.get(TRAINING_DRAW).cloned().unwrap_or(Value::Null);
        let mut draw: HashMap<String, f64> =
            serde_json::from_value(row["draw"].clone()).unwrap_or_default();
        // the trucks the supply hubs' wanted motorisation still takes (the tick's logistics
        // judgement, written once a game day): drawn from the same stock as the divisions'
        if let Some(t) = mem
            .get(HUB_TRUCKS)
            .and_then(|v| v["trucks"].as_f64())
            .filter(|t| *t > 0.0)
        {
            *draw.entry("motorized_equipment".into()).or_insert(0.0) += t;
        }
        let lines: Vec<(i64, String, i64, f64)> = Self::lines(pic);
        // the running operations' shortfall: their trucks for the starving hubs join the draw
        // (unless the tick's hub judgement already counted them); within a rank what the
        // fighting divisions lack goes first
        let ops = self
            .ops
            .as_ref()
            .filter(|(at, _)| pic.hour - *at < 2 * DAY)
            .map(|(_, o)| o.clone())
            .unwrap_or_default();
        // BEFORE THE WAR the plan's next declaration dates the trucks its forces take: they are
        // named like a running operation's, their factories capped at what meets them by the date
        let dated = if ops.armies.is_empty() {
            next_declaration(plan, pic)
        } else {
            None
        };
        let ops = match (&dated, &self.before) {
            (Some(_), Some((at, b))) if pic.hour - *at < 2 * DAY => b.clone(),
            _ => ops,
        };
        let dated = dated.filter(|_| !ops.armies.is_empty());
        if let Some(t) = ops
            .hub_trucks
            .filter(|t| *t > 0.0 && mem.get(HUB_TRUCKS).is_none())
        {
            *draw.entry(TRUCKS.into()).or_insert(0.0) += t;
        }
        let mut needs = factory_needs(&rows, &draw, &row["goal"], &lines, plan);
        let prior = row_needs(plan, pic.hour, &lines, &needs);
        needs.extend(prior);
        self.drop_other_pools(&mut d, pic, &mut needs);
        let named = ops.named();
        // while operations run: the plan's rows, then what they lack by what a factory-day there
        // buys them (ops_tier, ops_value: trucks that feed starving hubs before a stock already
        // drawn across more factories), then the rest; otherwise by rank, the named first
        needs.sort_by(|a, b| {
            let (ta, tb) = (ops_tier(a, &ops).0, ops_tier(b, &ops).0);
            let value = |n: &FactoryNeed| ops_value(n, &ops).unwrap_or(f64::NEG_INFINITY);
            ta.cmp(&tb).then(value(b).total_cmp(&value(a))).then(
                (!named.contains(archetype_of(&a.archetype)))
                    .cmp(&!named.contains(archetype_of(&b.archetype))),
            )
        });
        // the dated demand: by the declaration the trucks need N; the line's factories K meet it in
        // the days left (n.factory_days over them); a row once a game day
        let dated_k = dated.as_ref().and_then(|(target, at)| {
            let days = ((*at - pic.hour) as f64 / DAY as f64).max(1.0);
            let n = needs.iter().find(|n| archetype_of(&n.archetype) == TRUCKS);
            let k = n.and_then(|n| n.factory_days).map(|fd| (fd / days).ceil() as i64);
            let have = n.and_then(|n| n.line.as_ref()).map_or(0, |l| l.2);
            let stock = trucks_stock(&rows);
            if pic.hour / DAY != self.dated_day {
                self.dated_day = pic.hour / DAY;
                let need = ops.need_of(TRUCKS);
                let short = n.map_or(0.0, |n| n.lack);
                d.records.push(json!({"kind": "prewar_demand", "by": "pool:factories", "hour": pic.hour,
                    "chose": {"id": TRUCKS, "value": short},
                    "inputs": {"target": target, "declaration": at, "days": days, "need": need, "hub_trucks": ops.hub_trucks.map_or(json!("UNKNOWN:hub_trucks"), |t| json!(t)),
                        "hubs": ops.hubs.len(), "divisions_fed": ops.starving, "divisions": ops.divisions,
                        "stock": stock.map_or(json!("UNKNOWN:stock"), |s| json!(s)), "short": short,
                        "factories": k.map_or(json!("UNKNOWN:output_per_factory"), |k| json!(k)), "line_factories": have, "unknown": ops.unknown},
                    "why": match k {
                        Some(k) => format!("by the declaration on {target} in {days:.0} days the war's forces need {need:.0} trucks at their hubs' full motorisation: short by {short:.0}; {k} factories for {days:.0} days (the line has {have})"),
                        None => format!("by the declaration on {target} in {days:.0} days the war's forces need {need:.0} trucks: short by {short:.0}; the factories it takes are UNKNOWN (no truck line: its output per factory is unread)"),
                    }}));
            }
            k.map(|k| (k - have).max(0))
        });
        self.judge_raises(&mut d, pic.hour, &rows, &lines);
        // a capped line takes no more factories: the next need does
        needs.retain(|n| !self.capped.contains_key(archetype_of(&n.archetype)));
        // WHAT EACH LINE BUILDS (prodmix): one switch to a better researched design when it pays,
        // then the daily line_mix row; the need per line feeds the donor rule below
        if self.variant_step(&mut d, pic, plan, &lines, &rows, &needs, sig) {
            self.waiting = Some((pic.hour, sig));
            return d;
        }
        self.mix_row(&mut d, pic, plan, &lines, &rows, &draw, &row["goal"]);
        self.mix.draw = draw.clone();
        self.mix.goal = row["goal"].clone();
        if idle <= 0 {
            self.move_step(&mut d, pic, plan, &needs, &lines, &rows, sig, &ops);
            self.note_raises(&d, pic.hour, &rows, &lines);
            answer_shortfall(
                &mut d,
                pic.hour,
                &ops,
                &needs,
                &rows,
                &lines,
                self.resources.as_ref().map(|(_, r)| r),
            );
            self.once_a_day(&mut d, pic.hour);
            return d;
        }
        let mut left = idle;
        let mut chosen: Vec<String> = Vec::new();
        let mut rejected: Vec<Value> = Vec::new();
        // rank by rank (what nothing makes, what lacks now, the force goal, a drained stock), the
        // needs of a rank share what is left by the factory-days each lacks (a need no line makes
        // yet takes an equal share: its output per factory is unread)
        // the share's weight: factory-days, or while operations run the divisions a named need
        // serves (what a factory there buys them), in the decision row
        let tiers: Vec<(u8, Option<f64>, Option<usize>)> =
            needs.iter().map(|n| ops_tier(n, &ops)).collect();
        let mut weighing: Vec<Value> = Vec::new();
        let mut plan_took: Vec<String> = Vec::new();
        let mut ops_refused: Vec<String> = Vec::new();
        let mut group: Option<(u8, i64, f64, i64)> = None;
        for (i, n) in needs.iter().enumerate() {
            let (tier, weight, serves) = tiers[i];
            if left <= 0 {
                rejected.push(
                    json!({"id": n.archetype, "value": n.lack, "why": "no idle factory left"}),
                );
                if serves.is_some() {
                    ops_refused.push(n.archetype.clone());
                    weighing.push(json!({"archetype": n.archetype, "serves": serves, "factory_days": n.factory_days,
                        "per_factory_day": ops_value(n, &ops), "factories": 0}));
                }
                continue;
            }
            if group.is_none_or(|g| g.0 != tier) {
                let same: Vec<usize> = (0..needs.len()).filter(|j| tiers[*j].0 == tier).collect();
                let known: f64 = same
                    .iter()
                    .filter(|j| needs[**j].line.is_some())
                    .filter_map(|j| tiers[*j].1)
                    .sum();
                group = Some((tier, left, known, same.len() as i64));
            }
            let (_, pool, known, count) = group.unwrap_or((tier, left, 0.0, 1));
            let all = needs.len() as i64;
            let share = match (&n.line, weight) {
                // the plan's train line: its own size (logistics.trains.factories), else the one
                // factory the owner's standing rule puts on trains
                (None, _) if n.archetype.starts_with("train_equipment") => plan["logistics"]
                    ["trains"]["factories"]
                    .as_i64()
                    .unwrap_or(1),
                // a new line's output per factory is unread: an equal share of the idle ones
                (None, _) => (idle + all - 1) / all.max(1),
                (Some(_), Some(fd)) if known > 0.0 => ((pool as f64) * fd / known).ceil() as i64,
                _ => (pool + count - 1) / count.max(1),
            }
            .clamp(1, left)
            .min(n.want.unwrap_or(i64::MAX).max(1));
            // before the war the trucks take what meets the dated demand by the declaration, no more
            let share = match dated_k {
                Some(k) if archetype_of(&n.archetype) == TRUCKS => share.min(k),
                _ => share,
            };
            if share <= 0 {
                rejected.push(json!({"id": n.archetype, "value": n.lack, "why": "met by the declaration: the line's factories deliver the dated demand"}));
                continue;
            }
            let order = match &n.line {
                Some((index, equipment, have)) if !self.held.contains_key(index) => {
                    let id = format!("factories:{index}:{}", have + share);
                    let mut o = Order::new(
                        "factories",
                        id.clone(),
                        "hoi4_production_set",
                        json!({"line": index, "equipment": equipment, "factories": have + share}),
                    );
                    o.objects = vec![format!("line:{index}")];
                    o.cause = format!("{sig}:{index}");
                    self.sent.insert(id, *index);
                    Some((
                        o,
                        format!("line {index} ({equipment}) {have} -> {}", have + share),
                    ))
                }
                None if !self.held_new.contains_key(&n.archetype) => {
                    let id = format!("factories:add:{}:{share}", n.archetype);
                    let mut args = json!({"equipment": n.archetype, "factories": share});
                    if let Some((id, t)) = self.designs.as_ref().and_then(|(_, r)| {
                        Self::design_for(r, &n.archetype).map(|id| (id, prodmix::type_of(r, id)))
                    }) {
                        args["design"] = json!(id);
                        if let Some(t) = t {
                            args["equipment"] = json!(t);
                        }
                    }
                    let mut o = Order::new("factories", id.clone(), "hoi4_production_add", args);
                    o.objects = vec![format!("equipment:{}", n.archetype)];
                    o.cause = format!("{sig}:add:{}", n.archetype);
                    self.added.insert(id, n.archetype.clone());
                    Some((o, format!("a new {} line with {share}", n.archetype)))
                }
                _ => None,
            };
            let Some((mut o, what)) = order else {
                rejected.push(json!({"id": n.archetype, "value": n.lack, "why": "the game refused its line: held until the lines change"}));
                continue;
            };
            o.facts = vec!["production".into()];
            o.max_age = DAY;
            d.orders.push(o);
            left -= share;
            if serves.is_some() {
                weighing.push(json!({"archetype": n.archetype, "serves": serves, "factory_days": n.factory_days,
                    "per_factory_day": ops_value(n, &ops), "factories": share}));
            } else if tier == 0 && !ops.armies.is_empty() {
                plan_took.push(format!("{} ({share})", n.archetype));
            }
            chosen.push(format!("{what}: {}", n.why));
        }
        // the owner's plan rows keep the factories they fix: an operations' need left without a
        // factory after them is named against them, never taken from them
        if !plan_took.is_empty() && !ops_refused.is_empty() {
            d.records.push(json!({"kind": "plan_conflict", "by": "pool:factories", "hour": pic.hour,
                "chose": {"id": "military_factories", "value": idle},
                "inputs": {"plan_rows": plan_took, "operations_lack": ops_refused, "armies": ops.armies, "starving": ops.starving},
                "why": format!("the plan's production rows took {} of {idle} idle factories; the running operations' {} get only what the plan leaves",
                    plan_took.join(", "), ops_refused.join(", "))}));
        }
        // never a free factory: what no need takes goes to the running line that loses least
        if left > 0 {
            let mut rest: Vec<&(i64, String, i64, f64)> = lines
                .iter()
                .filter(|l| {
                    !self.held.contains_key(&l.0)
                        && !self.capped.contains_key(archetype_of(&l.1))
                        && !d
                            .orders
                            .iter()
                            .any(|o| o.objects.contains(&format!("line:{}", l.0)))
                })
                .collect();
            rest.sort_by(|a, b| b.3.total_cmp(&a.3).then(a.0.cmp(&b.0)));
            if let Some(best) = rest.first() {
                let id = format!("factories:{}:{}", best.0, best.2 + left);
                let mut o = Order::new(
                    "factories",
                    id.clone(),
                    "hoi4_production_set",
                    json!({"line": best.0, "equipment": best.1, "factories": best.2 + left}),
                );
                o.objects = vec![format!("line:{}", best.0)];
                o.cause = format!("{sig}:{}", best.0);
                o.facts = vec!["production".into()];
                o.max_age = DAY;
                self.sent.insert(id, best.0);
                d.orders.push(o);
                chosen.push(format!("line {} ({}) {} -> {}: {left} left over no need takes, to the line at the highest efficiency ({:.0}%)",
                    best.0, best.1, best.2, best.2 + left, best.3));
            } else if d.orders.is_empty() {
                d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": "military_factories"},
                    "why": format!("{idle} military factories idle: no equipment lacks and no military line the game has not refused")}));
                return d;
            }
        }
        if d.orders.is_empty() {
            return d;
        }
        self.waiting = Some((pic.hour, sig));
        answer_shortfall(
            &mut d,
            pic.hour,
            &ops,
            &needs,
            &rows,
            &lines,
            self.resources.as_ref().map(|(_, r)| r),
        );
        self.once_a_day(&mut d, pic.hour);
        d.records.push(json!({"kind": "choose", "by": "pool:factories",
            "chose": {"id": "military_factories", "objects": d.orders.iter().flat_map(|o| o.objects.clone()).collect::<Vec<_>>(),
                      "order": d.orders.iter().map(|o| o.tool.clone()).collect::<Vec<_>>(), "value": idle},
            "why": format!("{idle} idle military factories: {}", chosen.join("; ")),
            "inputs": {"operations": if ops.armies.is_empty() { json!(null) } else {
                json!({"armies": ops.armies, "divisions": ops.divisions, "starving": ops.starving,
                       "hub_trucks": ops.hub_trucks, "weighing": weighing, "unknown": ops.unknown}) }},
            "rejected": rejected}));
        self.note_raises(&d, pic.hour, &rows, &lines);
        d
    }
}

/// The equipment another pool builds, by the game's own classification (pure): every archetype
/// with a production line the game keeps as a non-military line (its line class: dockyards
/// build ships), and every equipment the game's naval production window offers
/// (hoi4_naval_production_options, when a picture carries it). Never a name list: a mod's ship
/// is the dockyards' because the game files it so. (archetype, evidence).
pub fn other_pool_archetypes(
    production: Option<&Value>,
    naval_options: Option<&Value>,
) -> Vec<(String, String)> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for l in production
        .and_then(|p| p["lines"].as_array())
        .into_iter()
        .flatten()
    {
        let (Some(kind), Some(eq)) = (l["line_kind"].as_str(), l["equipment_id"].as_str()) else {
            continue;
        };
        if kind != "military" {
            out.entry(archetype_of(eq).to_string()).or_insert_with(|| {
                format!(
                    "the game keeps its line {} as a {kind} line",
                    l["entry_index"]
                )
            });
        }
    }
    for o in naval_options
        .and_then(|o| o["designs"].as_array())
        .into_iter()
        .flatten()
    {
        if let Some(eq) = o["equipment"].as_str().filter(|e| !e.is_empty()) {
            out.entry(archetype_of(eq).to_string())
                .or_insert_with(|| "the game's naval production window offers it".to_string());
        }
    }
    out.into_iter().collect()
}

impl FactoriesLane {
    /// A need of this pool only when this pool builds it: the archetypes the game files under
    /// another pool (`other_pool_archetypes`, remembered once seen) leave the needs, in one
    /// `other_pool` row a game day with what says so (seen 1936-39: 559 submarine lines opened
    /// from the military pool, each a naval line that never counted as the row's).
    fn drop_other_pools(&mut self, d: &mut Decision, pic: &Picture, needs: &mut Vec<FactoryNeed>) {
        let naval = pic.extra(NAVAL_OPTIONS, &json!({}));
        for (a, why) in other_pool_archetypes(pic.get("production"), naval) {
            self.elsewhere.entry(a).or_insert(why);
        }
        let mut dropped: Vec<Value> = Vec::new();
        needs.retain(|n| match self.elsewhere.get(archetype_of(&n.archetype)) {
            Some(why) => {
                dropped
                    .push(json!({"id": n.archetype, "value": n.lack, "why": why, "need": n.why}));
                false
            }
            None => true,
        });
        if !dropped.is_empty() && pic.hour / DAY != self.elsewhere_day {
            self.elsewhere_day = pic.hour / DAY;
            d.records.push(json!({"kind": "other_pool", "by": "pool:factories", "hour": pic.hour,
                "chose": {"id": "military_factories"}, "rejected": dropped,
                "why": "military factories serve only what they build: these go to the pool the game builds them in"}));
        }
    }

    /// One shortfall_answer row a game day per item: the same day it repeats only when its answer
    /// changed (a refusal turned met by this decision's raise).
    fn once_a_day(&mut self, d: &mut Decision, hour: GameHour) {
        let day = hour / DAY;
        let answered = &mut self.answered;
        d.records.retain(|r| {
            if r["kind"] != "shortfall_answer" {
                return true;
            }
            let item = r["chose"]["id"].as_str().unwrap_or_default().to_string();
            let answer = r["answer"].as_str().unwrap_or_default().to_string();
            if answered
                .get(&item)
                .is_some_and(|(d0, a0)| *d0 == day && *a0 == answer)
            {
                return false;
            }
            answered.insert(item, (day, answer));
            true
        });
    }

    /// The state of each equipment a decision's orders raise, kept until the raise is judged (the
    /// first state before a run of raises stays: a raise is judged against what was there).
    fn note_raises(&mut self, d: &Decision, hour: GameHour, rows: &[Value], lines: &[MilLine]) {
        for o in &d.orders {
            let Some(eq) = o.args["equipment"].as_str() else {
                continue;
            };
            let up = match o.tool.as_str() {
                "hoi4_production_add" => true,
                "hoi4_production_set" => {
                    let before = lines
                        .iter()
                        .find(|l| json!(l.0) == o.args["line"])
                        .map_or(0, |l| l.2);
                    o.args["factories"].as_i64().unwrap_or(0) > before
                }
                _ => false,
            };
            let a = archetype_of(eq).to_string();
            if up && !self.raised.contains_key(&a) {
                if let Some(st) = line_state(&a, rows, lines) {
                    self.raised.insert(a, (st, hour));
                }
            }
        }
    }

    /// Every raise a daily tick has passed since is judged by what it added: output risen, the
    /// raise stands; output flat, the line is capped at its factories before the raise and a
    /// `line_output_flat` fault names the cause read. A cap lifts when its cause reads clear.
    fn judge_raises(
        &mut self,
        d: &mut Decision,
        hour: GameHour,
        rows: &[Value],
        lines: &[MilLine],
    ) {
        let resources = self
            .resources
            .as_ref()
            .filter(|(at, _)| hour - *at < DAY)
            .map(|(_, r)| r);
        let due: Vec<String> = self
            .raised
            .iter()
            .filter(|(_, (_, at))| hour - *at >= DAY)
            .map(|(a, _)| a.clone())
            .collect();
        for a in due {
            let Some((before, _)) = self.raised.remove(&a) else {
                continue;
            };
            let Some(now) = line_state(&a, rows, lines) else {
                continue;
            };
            let Some(cause) = raise_flat(&before, &now, resources) else {
                continue;
            };
            d.records.push(json!({"kind": "fault", "fault": "line_output_flat", "by": "pool:factories",
                "chose": {"id": a, "value": now.1},
                "inputs": {"before": {"factories": before.0, "per_day": before.1, "efficiency": before.2},
                           "now": {"factories": now.0, "per_day": now.1, "efficiency": now.2},
                           "resources": resources.map_or(json!("UNKNOWN"), |r| json!(short_resources(r)))},
                "why": format!("{a}: {:.0} -> {:.0} factories, output {:.2} -> {:.2} a day ({}): capped at {:.0}, the next need takes the factories",
                    before.0, now.0, before.1, now.1, cause.text(), before.0)}));
            self.capped.insert(a, (before, cause));
        }
        let lifted: Vec<String> = self
            .capped
            .iter()
            .filter(|(a, (before, cause))| {
                line_state(a, rows, lines).is_some_and(|now| cause.cleared(before, &now, resources))
            })
            .map(|(a, _)| a.clone())
            .collect();
        for a in lifted {
            if let Some((_, cause)) = self.capped.remove(&a) {
                d.records.push(json!({"kind": "choose", "by": "pool:factories", "chose": {"id": a},
                    "why": format!("{a}: the cap is lifted, its cause cleared ({})", cause.text())}));
            }
        }
    }
}

/// One equipment the divisions lack: the fielded divisions' shortfall plus what the queued
/// training lines still draw, less the stock; or a stock a war drains; or a train line the plan's
/// logistics asks while none runs.
#[derive(Debug, Clone)]
pub struct FactoryNeed {
    /// 0 nothing makes it, 1 lacking now, 2 the force goal ahead, 3 a drained stock
    pub rank: u8,
    pub archetype: String,
    /// the amount lacking (equipment units)
    pub lack: f64,
    /// the lack in factory-days at the archetype's own output per factory, when a line makes it
    pub factory_days: Option<f64>,
    /// the line that makes it (index, equipment, factories), the largest
    pub line: Option<(i64, String, i64)>,
    pub why: String,
    /// the factories the need asks at most (a production row's gap to its line size)
    pub want: Option<i64>,
}

/// The equipment needs, most urgent first: what nothing makes yet, then the lack in factory-days,
/// then what the land force goal still wants by its date (`goal`: the training lane's
/// goal_demand) beyond the stock and the lines' output until then, then the drained stocks by
/// their days of cover. Pure.
pub fn factory_needs(
    rows: &[Value],
    draw: &HashMap<String, f64>,
    goal: &Value,
    lines: &[(i64, String, i64, f64)],
    plan: &Value,
) -> Vec<FactoryNeed> {
    let line_of = |a: &str, row: &Value| -> Option<(i64, String, i64)> {
        lines
            .iter()
            .filter(|l| {
                l.1.starts_with(a)
                    || row["variants"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|x| x["type"] == json!(l.1)))
            })
            .max_by_key(|l| (l.2, -l.0))
            .map(|l| (l.0, l.1.clone(), l.2))
    };
    let mut out: Vec<(u8, f64, FactoryNeed)> = Vec::new();
    for row in rows {
        let Some(a) = row["archetype"].as_str() else {
            continue;
        };
        let short = row["fielded_short"].as_f64().unwrap_or(0.0);
        let stock = row["stockpile"]
            .as_f64()
            .or_else(|| row["cover_after_shortfall"].as_f64().map(|c| c + short))
            .unwrap_or(0.0);
        let drawn = draw
            .iter()
            .filter(|(k, _)| k.as_str() == a || k.starts_with(a))
            .map(|(_, v)| *v)
            .sum::<f64>();
        let made = row["produced_per_day"].as_f64().unwrap_or(0.0);
        let factories = row["factories"].as_f64().unwrap_or(0.0);
        let per_factory = (factories > 0.0 && made > 0.0).then_some(made / factories);
        let line = line_of(a, row);
        let lack = short + drawn - stock;
        if lack > 0.0 {
            let fd = per_factory.map(|p| lack / p);
            let mut why = format!("{a} lacks {lack:.0} (fielded short {short:.0}");
            if drawn > 0.0 {
                why.push_str(&format!(", queued lines draw {drawn:.0}"));
            }
            why.push_str(&format!(", stock {stock:.0})"));
            match (fd, &line) {
                (Some(fd), Some(_)) => why.push_str(&format!(
                    ": {fd:.0} factory-days at {:.2} a factory a day",
                    per_factory.unwrap_or(0.0)
                )),
                (_, None) => why.push_str(": no line makes it"),
                _ => {}
            }
            let (rank, key) = if line.is_none() {
                (0, lack)
            } else {
                (1, fd.unwrap_or(lack))
            };
            out.push((
                rank,
                key,
                FactoryNeed {
                    rank,
                    archetype: a.into(),
                    lack,
                    factory_days: fd,
                    line,
                    why,
                    want: None,
                },
            ));
            continue;
        }
        // the force goal: its divisions' equipment by its date, beyond the spare stock and what
        // the lines make until then
        let days = goal["days"].as_f64().unwrap_or(0.0);
        let wanted = goal["need"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| k.as_str() == a || k.starts_with(a))
            .filter_map(|(_, v)| v.as_f64())
            .sum::<f64>();
        let ahead = wanted - (-lack) - made * days;
        if wanted > 0.0 && days > 0.0 && ahead > 0.0 {
            let fd = per_factory.map(|p| ahead / p);
            let mut why = format!("{a}: the {}-division goal in {days:.0} days wants {wanted:.0} more ({} short at the {} need); {:.0} spare + {made:.1} a day leaves {ahead:.0}",
                goal["goal"], goal["short"], goal["template"].as_str().unwrap_or("?"), -lack);
            if line.is_none() {
                why.push_str(": no line makes it");
            }
            let (rank, key) = if line.is_none() {
                (0, ahead)
            } else {
                (2, fd.unwrap_or(ahead))
            };
            out.push((
                rank,
                key,
                FactoryNeed {
                    rank,
                    archetype: a.into(),
                    lack: ahead,
                    factory_days: fd,
                    line,
                    why,
                    want: None,
                },
            ));
            continue;
        }
        // a stock a war drains (the measured net is negative) runs out in its days of cover
        let net = row["net_per_day"].as_f64().unwrap_or(0.0);
        if net < 0.0 && line.is_some() {
            let spare = -lack;
            let days = spare / -net;
            let fd = per_factory.map(|p| -net / p);
            out.push((
                3,
                -days,
                FactoryNeed {
                    rank: 3,
                    archetype: a.into(),
                    lack: -net,
                    factory_days: fd,
                    line,
                    why: format!(
                        "{a} drains {:.1} a day: {spare:.0} spare lasts {days:.0} days",
                        -net
                    ),
                    want: None,
                },
            ));
        }
    }
    // the plan's logistics: a train line runs unless the plan declines it
    let trains = &plan["logistics"]["trains"];
    if *trains != json!(false)
        && !lines.iter().any(|l| l.1.starts_with("train_equipment"))
        && !out
            .iter()
            .any(|n| n.2.archetype.starts_with("train_equipment"))
        && rows.iter().any(|r| {
            r["archetype"]
                .as_str()
                .is_some_and(|a| a.starts_with("train_equipment"))
        })
    {
        out.push((
            0,
            0.0,
            FactoryNeed {
                rank: 0,
                archetype: "train_equipment".into(),
                lack: 0.0,
                factory_days: None,
                line: None,
                why: "the plan's logistics asks a train line and none runs".into(),
                want: None,
            },
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
    out.into_iter().map(|(_, _, n)| n).collect()
}

/// Days until a need's line covers its lack at its present output (the lack over the output a
/// day); a need no line makes, or a line that makes nothing, never covers it. Pure.
pub fn need_cover_days(n: &FactoryNeed, rows: &[Value]) -> f64 {
    if n.lack <= 0.0 {
        return 0.0;
    }
    let made = rows
        .iter()
        .find(|r| {
            r["archetype"]
                .as_str()
                .is_some_and(|x| archetype_of(x) == archetype_of(&n.archetype))
        })
        .and_then(|r| r["produced_per_day"].as_f64())
        .unwrap_or(0.0);
    if n.line.is_none() || made <= 0.0 {
        return f64::INFINITY;
    }
    n.lack / made
}

/// The factories a needed line gives at the margin and its days to cover after it: a line with
/// `have` factories making `made` a day, its need lacking `n.lack`, gives while its own days to
/// cover its deficits and queued draws stay at or under the target's (the balance of the two
/// lacks in factory-days: `n <= (b F_d - a F_t) / (a + b)`) and under `draw_cover` when the plan
/// sets it; with no target line to balance against only `draw_cover` bounds it. A draining stock
/// gives nothing. Pure.
pub fn needed_donor_gives(
    n: &FactoryNeed,
    have: i64,
    made: f64,
    drains: bool,
    target_fd: Option<f64>,
    target_have: i64,
    draw_cover: Option<f64>,
) -> Result<(i64, f64), &'static str> {
    if drains {
        return Err("its stock drains");
    }
    if have <= 1 || made <= 0.0 {
        return Err("its line makes too little to give");
    }
    let per = made / have as f64;
    let a = n.lack.max(0.0) / per;
    let mut most = have - 1;
    match (target_fd, draw_cover) {
        (Some(b), _) if b > 0.0 => {
            let at_balance = ((b * have as f64 - a * target_have as f64) / (a + b)).floor() as i64;
            most = most.min(at_balance);
        }
        (_, Some(_)) => {}
        _ => return Err("the target's lack is unpriced: no balance to give at"),
    }
    if let Some(h) = draw_cover {
        if a > 0.0 {
            most = most.min(have - (a / h).ceil() as i64);
        }
    }
    if most < 1 {
        return Err("it is needed: no factory to spare at the balance");
    }
    let days = a / (have - most) as f64;
    Ok((most, days))
}

/// The plan's next declaration (a `diplomacy` declare row's `expect` date) whose target is
/// neither an enemy nor capitulated: (target, hour), the earliest; a row whose date passed counts
/// while no war runs (the declaration waits on its conditions). Pure.
pub fn next_declaration(plan: &Value, pic: &Picture) -> Option<(String, GameHour)> {
    let wars = pic.get("wars");
    let tags = |k: &str| -> Vec<String> {
        wars.and_then(|w| w[k].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|t| t.as_str().map(str::to_string))
            .collect()
    };
    let (enemies, gone) = (tags("enemies"), tags("capitulated"));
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
        .filter(|(t, at)| {
            !enemies.contains(t) && !gone.contains(t) && (*at >= pic.hour || enemies.is_empty())
        })
        .min_by_key(|(_, at)| *at)
}

/// The truck stock of the stockpile rows (None unread).
fn trucks_stock(rows: &[Value]) -> Option<f64> {
    rows.iter().find(|r| r["archetype"] == json!(TRUCKS))?["stockpile"].as_f64()
}

/// Where a need stands in the idle factories' order and what weighs its share: (tier, weight,
/// divisions it serves). With no running operation: its rank and its factory-days (the old order).
/// While operations run: the plan's production rows first (what the owner's plan fixes is taken
/// off the top), then what the operations lack, weighed by the fighting divisions a factory there
/// serves (`OpsShortfall::serves`: trucks also feed the starving hubs), then the rest by rank. Pure.
pub fn ops_tier(n: &FactoryNeed, ops: &OpsShortfall) -> (u8, Option<f64>, Option<usize>) {
    if ops.armies.is_empty() {
        return (n.rank, n.factory_days, None);
    }
    if n.want.is_some() {
        return (0, n.factory_days, None);
    }
    let a = archetype_of(&n.archetype);
    if ops.named().contains(a) {
        let k = ops.serves(a);
        return (1, Some(k as f64), Some(k));
    }
    (2 + n.rank, n.factory_days, None)
}

/// What one factory-day buys the running operations on a need: the fighting divisions it serves
/// over the need's factory-days (None: not named, or its output per factory unread: UNKNOWN
/// counts after every known value).
pub fn ops_value(n: &FactoryNeed, ops: &OpsShortfall) -> Option<f64> {
    let (_, _, serves) = ops_tier(n, ops);
    Some(serves? as f64 / n.factory_days.filter(|f| *f > 0.0)?)
}

/// The economy's answer to the operations' shortfall: every archetype the running operations
/// name gets one row, met (its stock already covers their need, or an order of this decision
/// raises its line) or refused with the cost weighed (the need the factories went to instead and
/// both waits, or no factory free and no line able to give: the hold row lists each line). A war
/// bed counts the rows. Pure on the decision.
#[allow(clippy::too_many_arguments)]
pub fn answer_shortfall(
    d: &mut Decision,
    hour: GameHour,
    ops: &OpsShortfall,
    needs: &[FactoryNeed],
    rows: &[Value],
    lines: &[MilLine],
    resources: Option<&Value>,
) {
    // the strategic resources the lines lack (exec_economy's resource_need rows): a raise they
    // cut delivers less than its factories, so the answer names them
    let short_res: Vec<Value> = resources
        .map(|r| crate::exec_economy::resource_needs(hour, r))
        .unwrap_or_default()
        .into_iter()
        .map(|r| json!({"resource": r["resource"], "deficit": r["deficit"]}))
        .collect();
    // an order that adds a line or sets one above the factories it has now
    let raises = |o: &Order| {
        o.tool == "hoi4_production_add"
            || lines.iter().any(|l| {
                o.args["line"].as_i64() == Some(l.0)
                    && o.args["factories"].as_i64().is_some_and(|f| f > l.2)
            })
    };
    let raised = |a: &str| {
        d.orders.iter().find(|o| {
            raises(o)
                && o.args["equipment"]
                    .as_str()
                    .is_some_and(|e| archetype_of(e) == a)
        })
    };
    // the need the factories went to this decision (a raised line), with its wait
    let went: Option<(String, f64)> = d
        .orders
        .iter()
        .filter(|o| raises(o))
        .filter_map(|o| o.args["equipment"].as_str())
        .find_map(|e| {
            needs
                .iter()
                .find(|n| archetype_of(&n.archetype) == archetype_of(e))
        })
        .map(|n| (n.archetype.clone(), need_cover_days(n, rows)));
    let mut out: Vec<Value> = Vec::new();
    for a in ops.named() {
        let need = ops.need_of(&a);
        let stock = rows
            .iter()
            .find(|r| {
                r["archetype"]
                    .as_str()
                    .is_some_and(|x| archetype_of(x) == a)
            })
            .and_then(|r| r["stockpile"].as_f64());
        let own = needs.iter().find(|n| archetype_of(&n.archetype) == a);
        let wait = own.map(|n| need_cover_days(n, rows));
        let (answer, why) = if stock.is_some_and(|s| s >= need) {
            (
                "met",
                format!(
                    "its stock {:.0} covers the {need:.0} the operations need",
                    stock.unwrap_or(0.0)
                ),
            )
        } else if let Some(o) = raised(&a) {
            ("met", format!("{} {} (this decision)", o.tool, o.args))
        } else if own.is_none() {
            (
                "met",
                "no lack after the stock and the queued lines' draw: the lines make it in time"
                    .to_string(),
            )
        } else {
            match &went {
                Some((t, tw)) if archetype_of(t) != a => ("refused", format!(
                    "the factories went to {t} (its line covers its lack in {tw:.0} days) over {a} ({:.0} days at its present output)",
                    wait.unwrap_or(f64::INFINITY))),
                _ => ("refused", format!("no military factory free and no line could give ({a} waits {:.0} days at its present output; the pool's hold row names each line)",
                    wait.unwrap_or(f64::INFINITY))),
            }
        };
        out.push(json!({"kind": "shortfall_answer", "by": "pool:factories", "hour": hour, "answer": answer,
            "chose": {"id": a, "value": need},
            "inputs": {"need": need, "stock": stock.map_or(json!("UNKNOWN:stock"), |s| json!(s)), "armies": ops.armies,
                "resources_short": resources.map_or(json!("UNKNOWN:resources"), |_| json!(short_res)),
                "wait_days": wait.filter(|w| w.is_finite()), "rank": own.map(|n| n.rank)},
            "why": why}));
    }
    d.records.extend(out);
}

/// The archetype of an equipment id ("infantry_equipment_1" -> "infantry_equipment").
fn archetype_of(equipment: &str) -> &str {
    equipment
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches('_')
}

/// The plan's production rows due now, the newest per archetype (its `from` latest, the later
/// row on a tie): an older row the plan has since revised asks nothing. Pure.
fn due_rows(plan: &Value, now: GameHour) -> Vec<(&str, &Value)> {
    let mut newest: Vec<(&str, GameHour, &Value)> = Vec::new();
    for r in plan["production"].as_array().into_iter().flatten() {
        let Some(eq) = r["equipment"].as_str() else {
            continue;
        };
        let from = r["from"]
            .as_str()
            .and_then(crate::plan_predicate::date_hour)
            .unwrap_or(GameHour::MIN);
        if from > now {
            continue;
        }
        let a = archetype_of(eq);
        match newest.iter_mut().find(|x| x.0 == a) {
            Some(x) if from >= x.1 => *x = (a, from, r),
            Some(_) => {}
            None => newest.push((a, from, r)),
        }
    }
    newest.into_iter().map(|(a, _, r)| (a, r)).collect()
}

/// The factories a due plan production row keeps asking on an archetype (its standing demand):
/// a line holding them is not a donor below that count, so a line the plan still wants is never
/// emptied only to be refilled factory by factory (seen 1936-39: 318 sets on one motorised
/// line, 4 -> 1 -> 2 -> 3 -> 4, each refill diluting its efficiency). Pure.
pub fn row_floor(plan: &Value, now: GameHour, archetype: &str) -> Option<i64> {
    due_rows(plan, now)
        .into_iter()
        .find(|(a, _)| *a == archetype)
        .filter(|(_, r)| r["remove"] != json!(true))
        .and_then(|(_, r)| r["factories"].as_i64())
        .filter(|n| *n > 0)
}

/// The plan's production rows as prior needs of the factories pool (never an override): a row
/// whose `from` has come, with `factories` above what its equipment's lines hold, asks the gap,
/// ranked with the force goal (2), after what the divisions lack now; an equipment a computed need
/// already names is left to it. `remove` rows ask nothing (a line is never emptied by a row).
pub fn row_needs(
    plan: &Value,
    now: GameHour,
    lines: &[(i64, String, i64, f64)],
    computed: &[FactoryNeed],
) -> Vec<FactoryNeed> {
    let mut out: Vec<FactoryNeed> = Vec::new();
    for (a, r) in due_rows(plan, now) {
        let Some(n) = r["factories"].as_i64() else {
            continue;
        };
        if r["remove"] == json!(true) || n <= 0 {
            continue;
        }
        if computed
            .iter()
            .chain(out.iter())
            .any(|c| archetype_of(&c.archetype) == a)
        {
            continue;
        }
        let mine: Vec<&(i64, String, i64, f64)> =
            lines.iter().filter(|l| archetype_of(&l.1) == a).collect();
        let have: i64 = mine.iter().map(|l| l.2).sum();
        if have >= n {
            continue;
        }
        let line = mine
            .iter()
            .max_by_key(|l| (l.2, -l.0))
            .map(|l| (l.0, l.1.clone(), l.2));
        out.push(FactoryNeed { rank: 2, archetype: a.to_string(), lack: (n - have) as f64, factory_days: None,
            why: format!("the plan's production row asks {n} factories on {a}, its lines hold {have} (a prior)"),
            line, want: Some(n - have) });
    }
    out
}

/// The factories pool's one line rule, the price of a move: moving `n` factories to a line at
/// `to_eff` efficiency (a new line: `production_rules.new_line_efficiency`) from one at
/// `from_eff` loses the efficiency gap over the ramp (`ramp_days`, half of it on average) in
/// factory-days; the move delivers at most `gain_fd` factory-days the receiving need lacks, within
/// `horizon_days`. It pays when the gain passes the loss times `move_margin` (the hysteresis: a
/// line moved back must pay the ramp again, so no line flips). Returns (pays, gain, loss).
pub fn move_pays(
    plan: &Value,
    n: i64,
    from_eff: f64,
    to_eff: Option<f64>,
    gain_fd: Option<f64>,
) -> (bool, f64, f64) {
    let rules = &plan["production_rules"];
    let k = |key: &str, d: f64| {
        rules[key]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(d)
    };
    let to = to_eff
        .unwrap_or_else(|| k("new_line_efficiency", 0.1))
        .max(0.0);
    let from = from_eff.max(to).max(1e-6);
    let horizon = k("horizon_days", 180.0);
    let loss = n as f64 * k("ramp_days", 90.0) * 0.5 * (from - to) / from;
    let gain = gain_fd.unwrap_or(f64::INFINITY).min(n as f64 * horizon);
    (n > 0 && gain > loss * k("move_margin", 1.5), gain, loss)
}

// ---------------------------------------------------------------------------------------------
// Training

/// The training queue, on the game's no_divisions_in_training alert. How many lines to open is
/// computed, never a fixed number: the divisions that close the gap to the route's land force
/// (a goal: past it, what the spare equipment allows still trains) by the date of the next
/// theatre a division started now can still reach, bounded by what the stock left after the
/// fielded divisions' shortfall plus the lines' output by that date can equip (the game
/// reinforces first, so equipment the fielded divisions lack is not counted twice) and by the
/// manpower. A line nobody can equip is not opened and the record names the equipment that binds.
/// The plan's training rows come first (their queue, a date `when`, cap, deploy_state and
/// only_if_stockpile), bounded by the same computation. Ready lines without a location (the
/// deployment_ready alert) go to the own state nearest the danger, else the capital.
#[derive(Default)]
pub struct TrainingLane {
    /// hoi4_division_templates (hour, body): the queued lines per template
    templates: Option<(GameHour, Value)>,
    /// hoi4_template_get (hour, body): per template its fielded divisions, training days,
    /// manpower and equipment need
    details: Option<(GameHour, Value)>,
    /// template -> signature of its own template rows (the templates read and its detail) it was
    /// refused at, and the manpower that pays one more division of it: held until its rows change
    /// or the manpower reaches that (a 1939 campaign: a refused Panzer-Division was sent again
    /// every game day, 83 times, because the hold followed every template's reads and the daily
    /// manpower and was dropped in the pass that set it)
    held: HashMap<String, (u64, Option<f64>)>,
    /// an event window refused the last order (events_open): no order until an events read shows
    /// none open
    events_block: bool,
    /// the hour the in-process route refused a train order (ui_route_only): none for a game day
    route_block: Option<GameHour>,
    /// the reads' and the manpower's signature at the last refusal: no train order until it changes
    refused_block: Option<u64>,
    /// order id -> template
    sent: HashMap<String, String>,
    /// the hour a train order went out (the templates are read again before the next)
    waiting: Option<GameHour>,
    /// the hour ready lines were last given a location
    deployed: Option<GameHour>,
    /// the hour of the last decision made while the game's no-training alert was down: the lane
    /// decides once a game day against the force goal, the stock and the manpower whether or not
    /// the queue is empty (a queue refilled only when empty left a 1940 campaign at 128 divisions
    /// for eight months with 27,000 rifles and 1.4M men in stock)
    decided: Option<GameHour>,
    /// the template reads taken when a train order's outcome came back: no next order until a
    /// read after it (a read from before the order still shows its lines unqueued)
    reread_after: Option<u64>,
    /// the template reads taken so far (a count, so two reads within one game hour differ)
    template_reads: u64,
    told: Option<GameHour>,
    gate: Gate,
    watch: IdleWatch,
}

const TRAIN_ALERT: &str = "no_divisions_in_training";
const DEPLOY_ALERT: &str = "deployment_ready";
const TEMPLATES_READ: &str = "hoi4_division_templates";
const DETAILS_READ: &str = "hoi4_template_get";
/// The memory row the training lane writes after each template read: {hour, draw: {archetype:
/// what the queued lines still draw}}; the factories lane counts it as demand.
pub const TRAINING_DRAW: &str = "training:draw";
/// The key of the queued lines' manpower in the queued draw (beside the equipment archetypes).
const MANPOWER_KEY: &str = "manpower";
/// The most lines one train order queues (the tool's bound).
const TRAIN_MAX: u64 = 24;

/// The memory row in which the tick writes its own verdicts of the plan's `when` predicates the
/// core lanes read (decision rules, training rows, officer corps rows), judged by the tick's
/// evaluator (plan_run::judge: focuses, wars, stocks, dates...) once a game hour.
pub const WHEN_ROW: &str = "plan:when";

/// The plan predicates a core lane asks the tick to judge (their text is the key of WHEN_ROW).
pub fn core_whens(plan: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let rows = |k: &str| -> Vec<Value> {
        match &plan[k] {
            Value::Array(a) => a.clone(),
            o @ Value::Object(_) => vec![o.clone()],
            _ => Vec::new(),
        }
    };
    for r in rows("decision_rules")
        .iter()
        .chain(rows("training").iter())
        .chain(rows("officer_corps").iter())
    {
        let w = &r["when"];
        if !w.is_null() && !out.contains(w) {
            out.push(w.clone());
        }
    }
    out
}

/// A plan `when` as the core reads it: the tick's own verdict of this game hour (WHEN_ROW), else
/// what the core reads itself: dates ("YYYY.MM.DD", "date >= ...", "date:..."), `all` (false when
/// any part is false), `any` (true when any part is true), `not`. None: neither knows (the caller
/// says so in its record and treats the row as a prior).
fn plan_when(mem: &dyn Memory, when: &Value, now: GameHour) -> Option<bool> {
    if when.is_null() {
        return Some(true);
    }
    if let Some(row) = mem
        .get(WHEN_ROW)
        .filter(|r| r["hour"].as_i64().is_some_and(|h| now - h < DAY))
    {
        if let Some(b) = row["truth"][when.to_string()].as_bool() {
            return Some(b);
        }
    }
    when_date_holds(when, now)
}

/// The part of a `when` the core reads without the tick (see `plan_when`).
fn when_date_holds(when: &Value, now: GameHour) -> Option<bool> {
    match when {
        Value::Null => Some(true),
        Value::String(t) if t.trim().is_empty() => Some(true),
        Value::String(t) => {
            let t = t.trim();
            let d = t
                .strip_prefix("date >=")
                .or_else(|| t.strip_prefix("date:"))
                .unwrap_or(t)
                .trim();
            crate::plan_predicate::date_hour(d).map(|at| now >= at)
        }
        Value::Object(m) if m.len() == 1 && m.contains_key("all") => {
            let parts: Vec<Option<bool>> = m["all"]
                .as_array()?
                .iter()
                .map(|w| when_date_holds(w, now))
                .collect();
            if parts.contains(&Some(false)) {
                Some(false)
            } else if parts.iter().all(|p| *p == Some(true)) {
                Some(true)
            } else {
                None
            }
        }
        Value::Object(m) if m.len() == 1 && m.contains_key("any") => {
            let parts: Vec<Option<bool>> = m["any"]
                .as_array()?
                .iter()
                .map(|w| when_date_holds(w, now))
                .collect();
            if parts.contains(&Some(true)) {
                Some(true)
            } else if parts.iter().all(|p| *p == Some(false)) {
                Some(false)
            } else {
                None
            }
        }
        Value::Object(m) if m.len() == 1 && m.contains_key("not") => {
            when_date_holds(&m["not"], now).map(|b| !b)
        }
        _ => None,
    }
}

/// The route's land force goals ahead: (estimated divisions, date), earliest first; and the
/// largest estimate of all (the goal once every date has passed).
fn land_goals(plan: &Value, now: GameHour) -> (Vec<(u64, GameHour)>, Option<u64>) {
    let list = if plan["targets"].is_array() {
        &plan["targets"]
    } else {
        &plan["_targets"]
    };
    let rows: Vec<(u64, Option<GameHour>)> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["kind"] == json!("force.land"))
        .filter_map(|t| {
            let est = t["need"]["attack_divisions"]["est"].as_u64()?;
            Some((
                est,
                t["expect"]
                    .as_str()
                    .and_then(crate::plan_predicate::date_hour),
            ))
        })
        .collect();
    let mut ahead: Vec<(u64, GameHour)> = rows
        .iter()
        .filter_map(|(e, at)| at.filter(|a| *a > now).map(|a| (*e, a)))
        .collect();
    ahead.sort_by_key(|(_, at)| *at);
    (ahead, rows.iter().map(|(e, _)| *e).max())
}

/// The plan's force design goals of one template (`force_design.land` rows naming it): the
/// divisions it fields by each ready date, cumulative over its rows up to that date, earliest
/// first. Empty when the design names no row of it: the route's pooled land goal decides. Pure.
pub fn template_goals(plan: &Value, template: &str) -> Vec<(u64, GameHour)> {
    let mut rows: Vec<(GameHour, u64)> = plan["force_design"]["land"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["template"] == json!(template))
        .filter_map(|r| {
            Some((
                r["ready"]
                    .as_str()
                    .and_then(crate::plan_predicate::date_hour)?,
                r["count"].as_u64()?,
            ))
        })
        .collect();
    rows.sort();
    let mut sum = 0;
    let mut out: Vec<(u64, GameHour)> = Vec::new();
    for (at, n) in rows {
        sum += n;
        match out.last_mut() {
            Some(last) if last.1 == at => last.0 = sum,
            _ => out.push((sum, at)),
        }
    }
    out
}

/// What training a template can do now: the lines to open and why, every bound named.
#[derive(Debug, PartialEq)]
pub struct TrainingNeed {
    pub lines: u64,
    pub why: String,
    /// the divisions short of the land force goal a line started now can reach (fielded and
    /// queued counted); None without a goal
    pub short: Option<u64>,
}

/// The lines of `template` (its hoi4_template_get row) to open now. `stock`: hoi4_stockpile rows;
/// `manpower`: the country's available manpower; `fielded`, `queued`: all own divisions and lines;
/// `queued_draw`: what every queued line of every template still draws per equipment archetype
/// (they share the stock); `wanted`: a plan row's own queue gap, if any.
#[allow(clippy::too_many_arguments)]
pub fn training_need(
    plan: &Value,
    template: &Value,
    stock: &[Value],
    manpower: Option<f64>,
    fielded: u64,
    queued: u64,
    queued_draw: &HashMap<String, f64>,
    wanted: Option<u64>,
    now: GameHour,
) -> TrainingNeed {
    let totals = &template["totals"];
    let days = totals["training_days"].as_f64().filter(|d| *d > 0.0);
    let name = template["template"].as_str().unwrap_or("?");
    // the template's own goal from the force design (its fielded and queued divisions counted by
    // the caller), else the route's pooled land goal
    let design = template_goals(plan, name);
    let scope = if design.is_empty() {
        "the"
    } else {
        "its force design's"
    };
    let (ahead, largest) = if design.is_empty() {
        land_goals(plan, now)
    } else {
        (
            design.iter().filter(|(_, at)| *at > now).copied().collect(),
            design.last().map(|g| g.0),
        )
    };
    let mut said: Vec<String> = Vec::new();
    // the horizon: the first theatre a division started now is ready for
    let (goal, horizon) = match days {
        Some(t) => {
            let reachable = ahead.iter().find(|(_, at)| (*at - now) as f64 / 24.0 >= t);
            for (e, at) in ahead.iter().take_while(|g| Some(*g) != reachable) {
                said.push(format!(
                    "the date binds the {e}-division goal in {:.0} days (training takes {t:.0})",
                    (*at - now) as f64 / 24.0
                ));
            }
            match reachable {
                Some((e, at)) => (Some(*e), (*at - now) as f64 / 24.0),
                None if !ahead.is_empty() => {
                    return TrainingNeed {
                        lines: 0,
                        why: format!(
                            "{name}: {}; nothing started now is ready by a theatre's date",
                            said.join("; ")
                        ),
                        short: None,
                    };
                }
                None => (largest, t),
            }
        }
        None => {
            return TrainingNeed {
                lines: 0,
                why: format!("{name}: its training time is not read"),
                short: None,
            };
        }
    };
    let gap = goal.map(|g| g.saturating_sub(fielded + queued));
    match (goal, gap) {
        (Some(g), Some(0)) => said.push(format!("{fielded} fielded and {queued} queued meet {scope} {g}-division goal: only the spare equipment trains")),
        (Some(g), Some(n)) => said.push(format!("{n} short of {scope} {g}-division goal by {horizon:.0} days")),
        _ => said.push("no land force goal: the equipment decides".into()),
    }
    // the equipment a line started now draws while it trains: the stock after the fielded
    // divisions' shortfall and every queued line's draw, plus what the lines make during its
    // training days (never the output until the goal's date: what is made after the line is
    // trained equips the next lines, not this one)
    let train_days = days.unwrap_or(0.0);
    let mut equip: Option<(u64, String)> = None;
    for (archetype, per) in totals["equipment_need"].as_object().into_iter().flatten() {
        let Some(per) = per.as_f64().filter(|p| *p > 0.0) else {
            continue;
        };
        let Some(row) = stock.iter().find(|r| {
            r["archetype"].as_str().is_some_and(|a| {
                a == archetype || archetype.starts_with(a) || a.starts_with(archetype.as_str())
            })
        }) else {
            continue;
        };
        let cover = row["cover_after_shortfall"]
            .as_f64()
            .or_else(|| row["stockpile"].as_f64())
            .unwrap_or(0.0);
        let made = row["produced_per_day"].as_f64().unwrap_or(0.0).max(0.0);
        let drawn = queued_draw.get(archetype.as_str()).copied().unwrap_or(0.0);
        let avail = cover + made * train_days - drawn;
        let n = (avail / per).floor().max(0.0) as u64;
        if equip.as_ref().is_none_or(|(m, _)| n < *m) {
            let short = row["fielded_short"].as_f64().unwrap_or(0.0);
            // the stock after the shortfall already counts the reinforcement first: the fielded
            // divisions take what they lack before a new line draws anything
            let reinforce = if short > 0.0 {
                format!("the fielded divisions' shortfall of {short:.0} is made good first ({cover:.0} left in stock after it)")
            } else {
                format!("{cover:.0} in stock")
            };
            let queued_part = if drawn > 0.0 {
                format!(", less {drawn:.0} the queued lines still draw")
            } else {
                String::new()
            };
            equip = Some((n, format!("{archetype} equips {n}: {reinforce}, + {made:.1} a day over its {train_days:.0} training days{queued_part}, {per:.0} a division")));
        }
    }
    // manpower: what is free less what the queued lines still take
    let men_drawn = queued_draw.get(MANPOWER_KEY).copied().unwrap_or(0.0);
    let by_men = match (manpower, totals["manpower"].as_f64().filter(|m| *m > 0.0)) {
        (Some(have), Some(per)) => {
            let n = ((have - men_drawn) / per).floor().max(0.0);
            Some((
                n as u64,
                format!(
                    "manpower {have:.0}{} equips {n} at {per:.0} a division",
                    if men_drawn > 0.0 {
                        format!(" less {men_drawn:.0} the queued lines take")
                    } else {
                        String::new()
                    }
                ),
            ))
        }
        (None, _) => {
            said.push("manpower unread (the country read gave none): not a bound".into());
            None
        }
        _ => None,
    };
    if equip.is_none() {
        said.push(
            "no stockpile row matches the template's equipment: the equipment is not a bound"
                .into(),
        );
    }
    let mut lines = TRAIN_MAX;
    let mut binding = format!("the train order's bound {TRAIN_MAX}");
    let mut bound = |n: u64, why: String| {
        if n < lines {
            lines = n;
            binding = why;
        }
    };
    if let Some(n) = wanted {
        bound(n, format!("the plan's row asks {n}"));
    } else if let Some(n) = gap.filter(|n| *n > 0) {
        bound(n, format!("the gap of {n}"));
    }
    if let Some((n, why)) = equip {
        bound(n, why);
    }
    if let Some((n, why)) = by_men {
        bound(n, why);
    }
    TrainingNeed {
        lines,
        why: format!(
            "{name}: {lines} lines; bound by {binding}; {}",
            said.join("; ")
        ),
        short: gap,
    }
}

/// What a template's plan rows allow the "by need" fallback: nothing while no row's `when`
/// holds (the plan said not now), else at most the room under the holding rows' cap.
#[derive(Debug, PartialEq)]
enum RowLimit {
    Not(String),
    Room(Option<u64>),
}

impl TrainingLane {
    /// The once-a-game-day decision with the alert down is due.
    fn daily_due(&self, hour: GameHour) -> bool {
        self.decided.is_none_or(|t| hour - t >= DAY)
    }
    /// Per template named by a plan training row: what the fallback may train of it.
    fn row_limits(
        &self,
        mem: &dyn Memory,
        rows: &[&Value],
        hour: GameHour,
    ) -> HashMap<String, RowLimit> {
        let mut by: HashMap<String, (Vec<String>, Vec<Option<u64>>)> = HashMap::new();
        for row in rows {
            let Some(template) = row["template"].as_str() else {
                continue;
            };
            let e = by.entry(template.to_string()).or_default();
            match plan_when(mem, &row["when"], hour) {
                Some(true) => e.1.push(row["cap"].as_u64()),
                Some(false) => e.0.push("its row's when does not hold".into()),
                None => e.0.push("its row's when is unjudged".into()),
            }
        }
        by.into_iter()
            .map(|(t, (not, caps))| {
                let limit = if caps.is_empty() {
                    RowLimit::Not(not.join(", "))
                } else if caps.contains(&None) {
                    RowLimit::Room(None)
                } else {
                    let cap = caps.iter().flatten().copied().max().unwrap_or(0);
                    let used = self.fielded(&t) + self.queued(&t).unwrap_or(0);
                    RowLimit::Room(Some(cap.saturating_sub(used)))
                };
                (t, limit)
            })
            .collect()
    }
    fn stale(r: &Option<(GameHour, Value)>, hour: GameHour, after: Option<GameHour>) -> bool {
        r.as_ref()
            .is_none_or(|(at, _)| hour - *at >= DAY || after.is_some_and(|w| *at <= w && hour > w))
    }
    fn queued(&self, template: &str) -> Option<u64> {
        let (_, t) = self.templates.as_ref()?;
        t["templates"]
            .as_array()?
            .iter()
            .find(|r| r["template"] == json!(template))
            .map(|r| r["queued_lines"].as_u64().unwrap_or(0))
    }
    fn queued_all(&self) -> u64 {
        self.templates.as_ref().map_or(0, |(_, t)| {
            t["templates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["queued_lines"].as_u64())
                .sum()
        })
    }
    /// What the queued lines of every template still draw per equipment archetype (their lines x
    /// each division's need: the game equips a line as it trains).
    fn queued_of(&self, template: &str) -> u64 {
        self.templates.as_ref().map_or(0, |(_, t)| {
            t["templates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["template"] == json!(template))
                .filter_map(|r| r["queued_lines"].as_u64())
                .sum()
        })
    }
    fn queued_draw(&self) -> HashMap<String, f64> {
        let mut out: HashMap<String, f64> = HashMap::new();
        let Some((_, t)) = self.templates.as_ref() else {
            return out;
        };
        for r in t["templates"].as_array().into_iter().flatten() {
            let lines = r["queued_lines"].as_f64().unwrap_or(0.0);
            let Some(name) = r["template"].as_str().filter(|_| lines > 0.0) else {
                continue;
            };
            for (k, per) in self
                .detail(name)
                .and_then(|d| d["totals"]["equipment_need"].as_object())
                .into_iter()
                .flatten()
            {
                *out.entry(k.clone()).or_insert(0.0) += lines * per.as_f64().unwrap_or(0.0);
            }
            if let Some(m) = self
                .detail(name)
                .and_then(|d| d["totals"]["manpower"].as_f64())
            {
                *out.entry(MANPOWER_KEY.into()).or_insert(0.0) += lines * m;
            }
        }
        out
    }
    /// The equipment the next land force goal still wants: the divisions short of it (fielded and
    /// queued counted) at the most fielded template's need, by the goal's date. A goal, never a
    /// gate: it is demand for the factories months ahead. Null without a goal ahead.
    fn goal_demand(&self, plan: &Value, now: GameHour) -> Value {
        // the force design's templates: each one's next goal ahead at its own need, summed
        if let Some((_, d)) = self.details.as_ref() {
            let mut need: HashMap<String, f64> = HashMap::new();
            let (mut goal, mut short, mut first, mut names) =
                (0u64, 0u64, None::<GameHour>, Vec::new());
            for t in d["templates"].as_array().into_iter().flatten() {
                let Some(name) = t["template"].as_str() else {
                    continue;
                };
                let Some((g, at)) = template_goals(plan, name)
                    .into_iter()
                    .find(|(_, at)| *at > now)
                else {
                    continue;
                };
                let s = g.saturating_sub(self.fielded(name) + self.queued_of(name));
                goal += g;
                short += s;
                first = Some(first.map_or(at, |f: GameHour| f.min(at)));
                names.push(name.to_string());
                for (k, per) in t["totals"]["equipment_need"]
                    .as_object()
                    .into_iter()
                    .flatten()
                {
                    *need.entry(k.clone()).or_insert(0.0) += per.as_f64().unwrap_or(0.0) * s as f64;
                }
            }
            if let Some(at) = first {
                return json!({"goal": goal, "short": short, "days": (at - now) as f64 / 24.0, "template": names.join(", "), "need": need});
            }
        }
        let (ahead, _) = land_goals(plan, now);
        let Some((goal, at)) = ahead.first().copied() else {
            return Value::Null;
        };
        let short = goal.saturating_sub(self.fielded_all() + self.queued_all());
        let Some((_, d)) = self.details.as_ref() else {
            return Value::Null;
        };
        let Some(t) = d["templates"].as_array().and_then(|a| {
            a.iter()
                .max_by_key(|r| r["divisions_using_template"].as_u64().unwrap_or(0))
        }) else {
            return Value::Null;
        };
        let need: serde_json::Map<String, Value> = t["totals"]["equipment_need"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, per)| Some((k.clone(), json!(per.as_f64()? * short as f64))))
            .collect();
        json!({"goal": goal, "short": short, "days": (at - now) as f64 / 24.0, "template": t["template"], "need": need})
    }
    /// The signature of one template's own rows: its row of the templates read and its detail.
    fn own_sig(&self, template: &str) -> u64 {
        let row = self.templates.as_ref().and_then(|(_, t)| {
            t["templates"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["template"] == json!(template)))
                .map(|r| r.to_string())
        });
        owners::signature(&(row, self.detail(template).map(|r| r.to_string())))
    }
    fn detail(&self, template: &str) -> Option<&Value> {
        let (_, d) = self.details.as_ref()?;
        d["templates"]
            .as_array()?
            .iter()
            .find(|r| r["template"] == json!(template))
    }
    fn fielded(&self, template: &str) -> u64 {
        self.detail(template)
            .and_then(|r| r["divisions_using_template"].as_u64())
            .unwrap_or(0)
    }
    fn fielded_all(&self) -> u64 {
        self.details.as_ref().map_or(0, |(_, d)| {
            d["templates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["divisions_using_template"].as_u64())
                .sum()
        })
    }
    /// The first guard the stock does not meet (archetype -> least stock), else None.
    fn short(pic: &Picture, guards: &[(String, f64)]) -> Option<String> {
        let rows = pic.get("stockpile")?["equipment"].as_array()?;
        for (key, least) in guards {
            let row = rows.iter().find(|r| {
                r["archetype"] == json!(key)
                    || r["variants"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|x| x["type"] == json!(key)))
            });
            if let Some(held) = row.and_then(|r| r["stockpile"].as_f64()) {
                if held < *least {
                    return Some(format!("{key} stock {held:.0} below {least:.0}"));
                }
            }
        }
        None
    }
    fn guards(plan: &Value, row: &Value) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        for source in [&plan["training_rules"], row] {
            if let Some(m) = source["only_if_stockpile"].as_object() {
                for (k, n) in m {
                    out.push((k.clone(), n.as_f64().unwrap_or(0.0)));
                }
            }
        }
        out
    }
    fn quiet(&mut self, d: &mut Decision, hour: GameHour, why: String) {
        if self.told.is_none_or(|t| hour - t >= DAY) {
            self.told = Some(hour);
            d.records.push(json!({"kind": "hold", "by": "pool:training",
                "chose": {"id": "training"}, "why": why}));
        }
    }
    /// The free manpower (the country read's top bar figure), None when unread.
    fn manpower(pic: &Picture) -> Option<f64> {
        pic.get("country").and_then(|c| {
            c["fields"]["manpower"]["value"]
                .as_f64()
                .or(c["manpower"].as_f64())
        })
    }
    fn need(
        &self,
        pic: &Picture,
        plan: &Value,
        template: &str,
        wanted: Option<u64>,
    ) -> Option<TrainingNeed> {
        let row = self.detail(template)?;
        let stock: Vec<Value> = pic
            .get("stockpile")
            .and_then(|s| s["equipment"].as_array().cloned())
            .unwrap_or_default();
        let manpower = Self::manpower(pic);
        // a template the force design names is counted alone against its own goal
        let (fielded, queued) = if template_goals(plan, template).is_empty() {
            (self.fielded_all(), self.queued_all())
        } else {
            (self.fielded(template), self.queued_of(template))
        };
        Some(training_need(
            plan,
            row,
            &stock,
            manpower,
            fielded,
            queued,
            &self.queued_draw(),
            wanted,
            pic.hour,
        ))
    }
}

impl Lane for TrainingLane {
    fn name(&self) -> &'static str {
        "training"
    }
    fn sections(&self) -> &[&'static str] {
        &["alerts", "stockpile", "wars", "country"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.gate.asking(pic.hour)
            || (self.gate.owns()
                && (alert_up(pic, TRAIN_ALERT)
                    || alert_up(pic, DEPLOY_ALERT)
                    || self.waiting.is_some()
                    || self.daily_due(pic.hour)))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        if !self.gate.owns() || !(alert_up(pic, TRAIN_ALERT) || self.daily_due(pic.hour)) {
            return out;
        }
        if Self::stale(&self.templates, pic.hour, self.waiting)
            || self.reread_after.is_some_and(|n| n >= self.template_reads)
        {
            out.push((TEMPLATES_READ.to_string(), json!({})));
        }
        if Self::stale(&self.details, pic.hour, None) {
            out.push((DETAILS_READ.to_string(), json!({})));
        }
        if self.events_block {
            out.push((EVENTS_READ.to_string(), json!({})));
        }
        out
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
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "training", pic.hour) {
            return d;
        }
        let own = self.templates.as_ref().map(|_| self.queued_all() == 0);
        d.records
            .extend(self.watch.see(pic, TRAIN_ALERT, "training", true, own));
        let h = pic.hour;
        if let Some(b) = pic.extra(TEMPLATES_READ, &json!({})) {
            self.templates = Some((h, b.clone()));
            self.template_reads += 1;
        }
        if let Some(b) = pic.extra(DETAILS_READ, &json!({})) {
            self.details = Some((h, b.clone()));
        }
        // what the queued lines still draw, for the factories lane (a fresh read only)
        if pic.extra(TEMPLATES_READ, &json!({})).is_some()
            || pic.extra(DETAILS_READ, &json!({})).is_some()
        {
            d.writes.push(MemoryWrite {
                key: TRAINING_DRAW.into(),
                value: json!({"hour": h, "draw": self.queued_draw(), "goal": self.goal_demand(plan, h)}),
            });
        }
        let reads_sig = |l: &Self| {
            owners::signature(&(
                l.templates.as_ref().map(|(_, b)| b.to_string()),
                l.details.as_ref().map(|(_, b)| b.to_string()),
            ))
        };
        for o in outcomes {
            if let (Some(why), Some(t)) = (due_again(&o.result), self.sent.get(&o.id).cloned()) {
                if why != "ui_route_only" && !why.contains("inproc_route_unavailable") {
                    // never ran, no receipt, a route that failed: not the game's word: due again
                    d.records.push(json!({"kind": "retry", "by": "pool:training", "chose": {"id": t},
                        "why": format!("the order did not reach the game ({why}): not the game's word, due again now")}));
                    if o.id.starts_with("train:") {
                        self.waiting = None;
                    }
                    continue;
                }
            }
            if let (Result_::Refused(why) | Result_::Diverged(why), Some(t)) =
                (&o.result, self.sent.get(&o.id).cloned())
            {
                if why == "ui_route_only" || why.contains("inproc_route_unavailable") {
                    // the in-process route is switched off (not live-passed): no input fallback;
                    // asked again in a game day
                    self.route_block = Some(h);
                    d.records.push(json!({"kind": "hold", "by": "pool:training", "chose": {"id": t},
                        "why": "the in-process training route refused it (ui_route_only: its family is not switched on): no input fallback, asked again in a game day"}));
                } else if why.contains("already_stands") {
                    // the executor's own rule: an equal order was read back applied within the day
                    // (the lane decided again on a template read from before it): not the game's
                    // word on the template, so nothing is held; the next order waits for a read
                    // made after it
                    self.reread_after = Some(self.template_reads);
                    d.records.push(json!({"kind": "hold", "by": "pool:training", "chose": {"id": t},
                        "why": "an equal train order stands (already_stands): not a refusal of the template; the next order waits for a template read made after it"}));
                    if o.id.starts_with("train:") {
                        self.waiting = None;
                    }
                    continue;
                } else if why == "events_open" {
                    // the template is not at fault: an event window stands; wait for it to close
                    self.events_block = true;
                    d.records.push(json!({"kind": "hold", "by": "pool:training", "chose": {"id": t},
                        "why": "an event window refused the order (events_open): no train order until the events read shows none open"}));
                } else {
                    // the game disables training (a shared resource: manpower, the queue) or this
                    // template: the kind waits for the reads to change, never the next template
                    // straight after (each try is seconds of input)
                    let sig = reads_sig(self)
                        ^ owners::signature(&Self::manpower(pic).map(|m| m.to_bits()));
                    let men = Self::manpower(pic)
                        .zip(
                            self.detail(&t)
                                .and_then(|r| r["totals"]["manpower"].as_f64()),
                        )
                        .map(|(m, need)| m + need);
                    self.held.insert(t.clone(), (self.own_sig(&t), men));
                    self.refused_block = Some(sig);
                    d.records.push(json!({"kind": "hold", "by": "pool:training", "chose": {"id": t},
                        "why": format!("the game did not take it ({why}): no train order until the template reads or the manpower change")}));
                }
            }
            if !matches!(o.result, Result_::Pending) && o.id.starts_with("train:") {
                self.waiting = None;
                if o.result == Result_::Applied {
                    // the game took some or all of the lines: the next decision counts them
                    self.reread_after = Some(self.template_reads);
                }
            }
        }
        if let Some(e) = pic.extra(EVENTS_READ, &json!({})) {
            if e["events"].as_array().is_none_or(|a| a.is_empty()) {
                self.events_block = false;
            }
        }
        let men_now = Self::manpower(pic);
        let own: HashMap<String, u64> = self
            .held
            .keys()
            .map(|t| (t.clone(), self.own_sig(t)))
            .collect();
        self.held.retain(|t, (sig, men)| {
            own.get(t) == Some(sig) && !men.is_some_and(|m| men_now.is_some_and(|now| now >= m))
        });
        if self.waiting.is_some_and(|w| h - w >= DAY) {
            self.waiting = None;
        }
        let wars = pic.get("wars").cloned().unwrap_or(Value::Null);
        // ready lines without a location: once a day while the alert stands
        if alert_up(pic, DEPLOY_ALERT) && self.deployed.is_none_or(|at| h - at >= DAY) {
            if let Some(id) = crate::plan_run::training_deploy_state(&wars) {
                self.deployed = Some(h);
                let mut o = Order::new(
                    "training",
                    format!("deploy:{id}"),
                    "hoi4_deploy_locations",
                    json!({"state_id": id}),
                );
                o.objects = vec!["training:deploy".into()];
                o.cause = format!("deploy:{h}");
                o.max_age = DAY;
                d.records.push(json!({"kind": "choose", "by": "pool:training",
                    "chose": {"id": format!("deploy:{id}"), "order": "hoi4_deploy_locations"},
                    "why": "ready training lines without a location: the own state nearest the danger, else the capital"}));
                d.orders.push(o);
            }
        }
        if self.waiting.is_some() {
            self.watch.judged(Verdict::Acted);
        }
        let alert = alert_up(pic, TRAIN_ALERT);
        if self.waiting.is_some() || (!alert && !self.daily_due(h)) {
            return d;
        }
        if let Some(after) = self.reread_after {
            if self.template_reads <= after {
                return d;
            }
            self.reread_after = None;
        }
        if !alert {
            self.decided = Some(h);
        }
        if self.events_block {
            self.quiet(&mut d, h, "nothing trains while an event window stands (the last order was refused events_open)".into());
            return d;
        }
        let block_sig =
            reads_sig(self) ^ owners::signature(&Self::manpower(pic).map(|m| m.to_bits()));
        if self.refused_block.is_some_and(|s| s == block_sig) {
            self.quiet(&mut d, h, "nothing trains: the game refused the last order and neither the template reads nor the manpower changed since".into());
            return d;
        }
        self.refused_block = None;
        if self.route_block.is_some_and(|at| h - at < DAY) {
            self.quiet(&mut d, h, "nothing trains: the in-process training route refused the last order (ui_route_only) and input is never its fallback".into());
            return d;
        }
        if self.templates.is_none() || self.details.is_none() {
            self.quiet(&mut d, h, "nothing trains; the template reads have not answered (hoi4_division_templates, hoi4_template_get)".into());
            return d;
        }
        let deploy_default = crate::plan_run::training_deploy_state(&wars);
        let rows: Vec<&Value> = match &plan["training"] {
            r @ Value::Object(_) => vec![r],
            Value::Array(a) => a.iter().filter(|v| v.is_object()).collect(),
            _ => Vec::new(),
        };
        let mut why_not: Vec<String> = Vec::new();
        let mut pick: Option<(String, u64, Option<i64>, String)> = None;
        let rows_empty = rows.is_empty();
        let limits = self.row_limits(mem, &rows, h);
        if !rows.is_empty() {
            // several rows of one template add up (the game counts queued lines per template)
            let mut before: HashMap<String, u64> = HashMap::new();
            for row in rows {
                let template = row["template"].as_str().unwrap_or("").to_string();
                let Some(have) = self.queued(&template) else {
                    why_not.push(format!("{template}: no such template in the game"));
                    continue;
                };
                match plan_when(mem, &row["when"], h) {
                    Some(true) => {}
                    Some(false) => {
                        why_not.push(format!("{template}: its when does not hold"));
                        continue;
                    }
                    None => {
                        why_not.push(format!(
                            "{template}: its when is read by neither the tick nor the core"
                        ));
                        continue;
                    }
                }
                if self.held.contains_key(&template) {
                    why_not.push(format!(
                        "{template}: held after a refusal until the template reads change"
                    ));
                    continue;
                }
                let prior = before.entry(template.clone()).or_insert(0);
                let target = *prior + crate::plan_run::training_row_queue(row, h);
                *prior = target;
                if have >= target {
                    why_not.push(format!(
                        "{template}: {have} lines queued, its queue is full"
                    ));
                    continue;
                }
                let mut wanted = target - have;
                if let Some(cap) = row["cap"].as_u64() {
                    let n = self.fielded(&template);
                    let room = cap.saturating_sub(n + have);
                    if room == 0 {
                        why_not.push(format!(
                            "{template}: at its cap ({n} fielded + {have} queued >= {cap})"
                        ));
                        continue;
                    }
                    wanted = wanted.min(room);
                }
                let Some(need) = self.need(pic, plan, &template, Some(wanted)) else {
                    why_not.push(format!("{template}: no template detail read"));
                    continue;
                };
                // the row's stock threshold is a prior: the computation (stock after the fielded
                // shortfall plus the lines' output up to the next reachable theatre) overrules it
                let short = Self::short(pic, &Self::guards(plan, row));
                if need.lines == 0 {
                    why_not.push(match short {
                        Some(s) => format!("{template}: {s}, and {}", need.why),
                        None => need.why,
                    });
                    continue;
                }
                let deploy = row["deploy_state"].as_i64().or(deploy_default);
                let why = match short {
                    Some(s) => format!("the plan's training row; the computation overrules its stock threshold ({s}): {}", need.why),
                    None => format!("the plan's training row; {}", need.why),
                };
                pick = Some((template, need.lines, deploy, why));
                break;
            }
        }
        // the plan's rows are a prior: when they open no line, the lane's own computation decides
        // among the templates that exist
        if pick.is_none() {
            // by need: the templates the fielded divisions use, most used first
            let mut names: Vec<(u64, String)> =
                self.details.as_ref().map_or(Vec::new(), |(_, t)| {
                    t["templates"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|r| r["template"].as_str().map(str::to_string))
                        .filter(|n| !self.held.contains_key(n))
                        .map(|n| (self.fielded(&n), n))
                        .collect()
                });
            names.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            // every template the game has, most fielded first: one the equipment or the
            // manpower does not bind (a template of other equipment) trains when the usual do not
            for (_, template) in names.iter() {
                // a template the plan's rows name trains by need only within those rows: never
                // while no row's when holds, never past the holding rows' cap
                let room = match limits.get(template) {
                    Some(RowLimit::Not(why)) => {
                        why_not.push(format!(
                            "{template}: by need only within its plan rows: {why}"
                        ));
                        continue;
                    }
                    Some(RowLimit::Room(Some(0))) => {
                        why_not.push(format!(
                            "{template}: by need only within its plan rows: at its rows' cap"
                        ));
                        continue;
                    }
                    Some(RowLimit::Room(r)) => *r,
                    None => None,
                };
                match self.need(pic, plan, template, None) {
                    // the queue is not empty (the alert is down): a new line only for the
                    // divisions the force goal still lacks, never the spare equipment alone
                    Some(need) if !alert && need.short.is_none_or(|n| n == 0) => {
                        why_not.push(format!("{template}: lines are queued and the force goal lacks no division ({})", need.why));
                    }
                    Some(need) if need.lines > 0 => {
                        let mut lines = need.lines;
                        let mut why = format!("by need; {}", need.why);
                        if let Some(r) = room.filter(|r| *r < lines) {
                            lines = r;
                            why = format!("{why}; its plan rows' cap leaves room for {r}");
                        }
                        if !alert {
                            why = format!("{why}; decided with lines queued (the daily decision, not the empty-queue alert)");
                        }
                        pick = Some((template.clone(), lines, deploy_default, why));
                        break;
                    }
                    Some(need) => why_not.push(need.why),
                    None => why_not.push(format!("{template}: no template detail read")),
                }
            }
            if names.is_empty() {
                why_not.push("no template the game has not refused".into());
            }
        }
        if let Some(p) = pick.as_mut().filter(|_| !rows_empty) {
            if !p.3.starts_with("the plan's") {
                p.3 = format!(
                    "the plan's rows opened no line ({}); {}",
                    why_not
                        .iter()
                        .take(4)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("; "),
                    p.3
                );
            }
        }
        let Some((template, count, deploy, why)) = pick else {
            // judged: every template is bound (equipment, manpower, its queue): no room, not idle
            self.watch.judged(Verdict::NoRoom);
            let shown: Vec<String> = why_not.iter().take(6).cloned().collect();
            self.quiet(&mut d, h, format!("nothing trains: {}", shown.join("; ")));
            return d;
        };
        // the train tool needs a location (a queue without one never deploys)
        let Some(deploy) = deploy else {
            self.quiet(&mut d, h, format!("{template}: {count} lines wanted, no deploy state (no plan row names one, the wars read gives no capital or front state)"));
            return d;
        };
        let args = json!({"template": template, "count": count, "deploy_state_id": deploy});
        // the request id takes ASCII letters, digits and -_.: only: a template's shown name
        // ("Chuton-chi Shidan") is made safe, hashed when changed
        let id = crate::exec_core::request_id(&format!("train:{template}"));
        let mut o = Order::new("training", id.clone(), "hoi4_train", args);
        o.objects = vec![format!("training:{template}")];
        o.cause = format!("{h}:{template}:{count}");
        o.max_age = DAY;
        self.sent.insert(id, template.clone());
        self.waiting = Some(h);
        let (fielded, queued) = (self.fielded_all(), self.queued_all());
        d.records.push(json!({"kind": "choose", "by": "pool:training",
            "chose": {"id": template, "order": "hoi4_train", "count": count, "deploy_state": deploy},
            "facts": {"no_training_alert": alert, "fielded": fielded, "queued": queued},
            "why": why}));
        d.orders.push(o);
        self.watch.judged(Verdict::Acted);
        d
    }
}

// ---------------------------------------------------------------------------------------------
// Decisions

/// Decisions, on the game's decisions_available alert: the plan's rows first (`decisions`, and
/// `decision_rules` with their target, `max` and a date `when`; a never-take rule is never
/// taken), then any other offered decision by value: what its effects give (crate::pick_value,
/// in factory-years for this country, from the game's own scripts) per political power, taken
/// only with the power above what the plan's own political picks hold. The listing opens the
/// panel (it takes the input lease), so it goes the slow path as a read order, at most once a
/// game day, at once when the alert rises and after a take; the take follows from that listing.
///
/// No rest by the clock: a taken decision is held until a listing made after the take shows it
/// enabled again (no timer of it running); a refused one until what refused it changed: the
/// power reaches its cost (a refusal for power), else its own rows in the listing or the open
/// events differ from those at the refusal.
#[derive(Default)]
pub struct DecisionsLane {
    /// the last listing (hour asked, body)
    listing: Option<(GameHour, Value)>,
    /// the read order out and its hour (its answer comes back as `answer:<id>`)
    asked: Option<(GameHour, String)>,
    /// hoi4_economy (hour, body): political power and the country the value is judged for
    economy: Option<(GameHour, Value)>,
    /// the open events' signature (hoi4_events), read while a take is out or a refusal is held
    events: Option<u64>,
    /// decision -> why it is not offered again until a fact changes
    held: HashMap<String, DecisionHold>,
    /// decision -> hour its take went out (no second take until its outcome)
    pending: HashMap<String, GameHour>,
    /// the hour of the last take the game applied (the next listing is due at once)
    changed: Option<GameHour>,
    /// rule id -> successful takes
    taken: HashMap<String, u64>,
    /// order id -> (decision, rule id)
    sent: HashMap<String, (String, Option<String>)>,
    alert_since: Option<GameHour>,
    told: Option<GameHour>,
    /// the hour the pure state read was asked and did not answer: the panel listing stands in
    /// for a game day
    state_failed: Option<GameHour>,
    /// the hour the pure state read was last asked
    state_asked: Option<GameHour>,
    /// order id -> (the power held when the take went out, the cost the read gave)
    sent_pp: HashMap<String, (f64, f64)>,
    /// the power last read (hour, amount) and the income measured between reads with no take
    pp_seen: Option<(GameHour, f64)>,
    income: Option<f64>,
    /// a decision of positive value the power pays sat untaken at the last decision (the only
    /// case a standing alert is a fault)
    worth_untaken: Option<bool>,
    /// the signature of the rows a decline was last said for
    declined_sig: Option<u64>,
    /// since when the read of the plan's picks' value has not answered, and when its fault was
    /// last written
    value_unread_since: Option<GameHour>,
    value_fault_told: Option<GameHour>,
    /// a take the game applied: the next read of the power is checked against its read cost
    /// (live: 20 power left in a batch with a take whose script costs 0; the cause is unfound)
    learning: Option<(String, f64, f64)>,
    /// the own states (hour, rows): what a state-scoped effect is worth
    own_states: Option<(GameHour, Vec<Value>)>,
    gate: Gate,
    watch: IdleWatch,
}

/// Why a decision is not offered again, and the facts that release it.
#[derive(Clone, Debug, PartialEq)]
enum DecisionHold {
    /// taken at this hour: offered again once a listing asked later shows it enabled
    Taken(GameHour),
    /// refused with `code` at `at`: its rows' signature, the power and its cost, the open events
    Refused {
        code: String,
        at: GameHour,
        rows: u64,
        pp: f64,
        cost: Option<f64>,
        events: Option<u64>,
    },
}

const DECISION_ALERT: &str = "decisions_available";
/// The panel listing: the fallback while the pure read does not answer.
const DECISIONS_READ: &str = "hoi4_decisions_list";
/// The pure read (no window, no input): every decision the game offers the country with the
/// game's own `enabled` and the first reason it is `blocked`, and the political power held. Read
/// every hour the alert stands: the lane decides on what changed that hour.
const DECISIONS_STATE: &str = "hoi4_decisions_state";
const EVENTS_READ: &str = "hoi4_events";

/// The rows of `key` in a listing, as the facts a refusal rests on (enabled, timer, title, cost).
fn decision_rows_sig(listing: &Value, key: &str) -> u64 {
    let mut rows: Vec<String> = listing["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["decision"] == json!(key))
        .map(|r| {
            format!(
                "{}|{}|{}|{}",
                r["enabled"], r["active_timer"], r["title"], r["cost"]
            )
        })
        .collect();
    rows.sort();
    owners::signature(&rows)
}

/// The open events (their keys, in order), as a signature.
fn events_sig(body: &Value) -> u64 {
    let keys: Vec<String> = body["events"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| e["event"].to_string())
        .collect();
    owners::signature(&keys)
}

/// A row of `key` is offered: enabled, and no timer of the decision runs.
fn decision_ready(listing: &Value, key: &str) -> bool {
    let rows: Vec<&Value> = listing["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["decision"] == json!(key))
        .collect();
    !rows.iter().any(|r| r["active_timer"] == json!(true))
        && rows.iter().any(|r| r["enabled"] == json!(true))
}

impl DecisionHold {
    /// Whether the facts the hold rests on changed (`listed`: the hour the listing was asked).
    fn released(
        &self,
        key: &str,
        listing: &Value,
        listed: GameHour,
        pp: Option<f64>,
        events: Option<u64>,
    ) -> Option<String> {
        match self {
            DecisionHold::Taken(at) => (listed > *at && decision_ready(listing, key))
                .then(|| "a listing after the take shows it enabled again".to_string()),
            DecisionHold::Refused {
                code,
                at,
                rows,
                pp: was,
                cost,
                events: ev,
            } => {
                if code == "insufficient_political_power" {
                    let now = pp?;
                    return match cost {
                        Some(c) if now + 1e-6 >= *c => {
                            Some(format!("the power {now:.0} reaches its cost {c:.0}"))
                        }
                        None if now > *was => {
                            Some(format!("the power rose from {was:.0} to {now:.0}"))
                        }
                        _ => None,
                    };
                }
                if listed > *at && decision_rows_sig(listing, key) != *rows {
                    return Some(format!(
                        "its rows in the listing changed since the refusal ({code})"
                    ));
                }
                if ev.is_some() && events.is_some() && events != *ev {
                    return Some(format!(
                        "the open events changed since the refusal ({code})"
                    ));
                }
                None
            }
        }
    }
}

impl DecisionsLane {
    fn pp(&self) -> Option<f64> {
        // the state read carries the power held with its rows
        if let Some(p) = self
            .listing
            .as_ref()
            .and_then(|(_, l)| l["political_power"].as_f64())
        {
            return Some(p);
        }
        let (_, e) = self.economy.as_ref()?;
        e["political_power"]["raw_signed"]
            .as_f64()
            .map(|r| r / 100_000.0)
    }
    /// Whether the pure read is the listing now (not while it failed in the last game day).
    fn state_read(&self, hour: GameHour) -> bool {
        self.state_failed.is_none_or(|at| hour - at >= DAY)
    }
    fn quiet(&mut self, d: &mut Decision, hour: GameHour, why: String) {
        if self.told.is_none_or(|t| hour - t >= DAY) {
            self.told = Some(hour);
            d.records
                .push(json!({"kind": "hold", "by": "pool:decisions",
                "chose": {"id": "decisions"}, "why": why}));
        }
    }
    /// The listing is due: none in the last game day, the alert rose after the last, or a take
    /// changed what is offered since.
    fn listing_due(&self, hour: GameHour) -> bool {
        match &self.asked {
            Some((at, _)) => {
                hour - *at >= DAY
                    || self.alert_since.is_some_and(|s| s > *at)
                    || self.changed.is_some_and(|c| c >= *at)
            }
            None => true,
        }
    }
    /// The open events are read while a take is out or a refusal waits on them.
    fn wants_events(&self) -> bool {
        !self.pending.is_empty()
            || self.held.values().any(|h| matches!(h, DecisionHold::Refused { code, .. } if code != "insufficient_political_power"))
    }
}

/// The daily political power gain a read carries (`political_power_daily_gain`, a number or
/// `{value}`); None while no read carries it.
fn econ_gain(economy: Option<&Value>) -> Option<f64> {
    let g = &economy?["political_power_daily_gain"];
    g.as_f64().or(g["value"].as_f64()).filter(|v| *v > 0.0)
}

impl Lane for DecisionsLane {
    fn name(&self) -> &'static str {
        "decisions"
    }
    fn sections(&self) -> &[&'static str] {
        &["alerts"]
    }
    fn due(&self, pic: &Picture, mem: &dyn Memory) -> bool {
        self.gate.asking(pic.hour)
            || (self.gate.owns()
                && (alert_up(pic, DECISION_ALERT)
                    || self.asked.as_ref().is_some_and(|(_, id)| {
                        mem.get(&format!("answer:{id}"))
                            .is_some_and(|v| !v.is_null())
                    })))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        if !self.gate.owns() || !alert_up(pic, DECISION_ALERT) {
            return out;
        }
        if self.economy.as_ref().is_none_or(|(at, _)| {
            pic.hour - *at >= DAY || self.listing.as_ref().is_some_and(|(l, _)| l > at)
        }) {
            out.push((ECONOMY.to_string(), json!({})));
        }
        if self.wants_events() {
            out.push((EVENTS_READ.to_string(), json!({})));
        }
        if self.state_read(pic.hour) {
            out.push((DECISIONS_STATE.to_string(), json!({})));
        }
        if let Some(tag) = self
            .economy
            .as_ref()
            .and_then(|(_, e)| e["player"].as_str())
        {
            if self
                .own_states
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY)
            {
                out.push((STATES.to_string(), own_states_args(tag)));
            }
        }
        out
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
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "decisions", pic.hour) {
            return d;
        }
        let h = pic.hour;
        let alert = alert_up(pic, DECISION_ALERT);
        if alert {
            self.alert_since.get_or_insert(h);
        } else {
            self.alert_since = None;
        }
        // the alert is a fault only while a decision worth taking and paid for sits untaken; a
        // declined decision is a decision made
        d.records.extend(self.watch.see(
            pic,
            DECISION_ALERT,
            "decisions",
            true,
            self.worth_untaken,
        ));
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((h, e.clone()));
        }
        if let Some(tag) = self
            .economy
            .as_ref()
            .and_then(|(_, e)| e["player"].as_str().map(str::to_string))
        {
            if let Some(s) = pic.extra(STATES, &own_states_args(&tag)) {
                let rows: Vec<Value> = s["states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| r["owner"] == r["controller"])
                    .cloned()
                    .collect();
                self.own_states = Some((h, rows));
            }
        }
        if let Some(e) = pic.extra(EVENTS_READ, &json!({})) {
            self.events = Some(events_sig(e));
        }
        // the pure read, every hour the alert stands; asked and unanswered, the panel stands in
        match pic.extra(DECISIONS_STATE, &json!({})) {
            Some(v) if v["decisions"].is_array() => {
                self.listing = Some((h, v.clone()));
                self.state_failed = None;
            }
            _ if self.state_asked.is_some_and(|at| at < h) && self.state_read(h) && alert => {
                self.state_failed = Some(h);
                d.records.push(json!({"kind": "hold", "by": "pool:decisions", "chose": {"id": DECISIONS_STATE},
                    "why": "the pure decisions read did not answer: the panel listing stands in for a game day"}));
            }
            _ => {}
        }
        self.state_asked = (alert && self.state_read(h)).then_some(h);
        // the listing the slow path made (kept with the hour it was asked)
        if let Some((at, id)) = &self.asked {
            let key = format!("answer:{id}");
            if let Some(v) = mem.get(&key).filter(|v| !v.is_null()) {
                self.listing = Some((*at, v.clone()));
                d.writes.push(MemoryWrite {
                    key,
                    value: Value::Null,
                });
            }
        }
        let pp_now = self.pp();
        // a fresh read after an applied take: the power before and after against the read cost;
        // a difference beyond the day's gain is a fault row (its cause is not the take's cost)
        if let (Some((key, before, cost)), Some((at, _)), Some(now)) =
            (self.learning.clone(), self.listing.as_ref(), pp_now)
        {
            if *at > self.changed.unwrap_or(0) {
                self.learning = None;
                let spent = before - now;
                let kind = if (spent - cost).abs() > 1.0 + 0.1 * cost.abs() && spent > cost {
                    "fault"
                } else {
                    "spent"
                };
                d.records.push(json!({"kind": kind, "by": "pool:decisions", "chose": {"id": key},
                    "pp": {"before": before, "after": now, "read_cost": cost},
                    "why": format!("political power {before:.2} -> {now:.2} across the take ({spent:+.2} spent) against a read cost of {cost:.0}{}",
                        if kind == "fault" { ": the power that left is not the decision's cost" } else { "" })}));
            }
        }
        for o in outcomes {
            if let Some((key, rule)) = self.sent.get(&o.id).cloned() {
                match &o.result {
                    Result_::Pending => continue,
                    Result_::Applied => {
                        if let Some((before, cost)) = self.sent_pp.remove(&o.id) {
                            self.learning = Some((key.clone(), before, cost));
                        }
                        self.held.insert(key.clone(), DecisionHold::Taken(h));
                        if let Some(r) = rule {
                            *self.taken.entry(r).or_insert(0) += 1;
                        }
                        // the take changed what is enabled: the next listing judges again
                        self.listing = None;
                        self.changed = Some(h);
                    }
                    Result_::Refused(why) | Result_::Diverged(why)
                        if due_again(&o.result).is_some() =>
                    {
                        d.records.push(json!({"kind": "retry", "by": "pool:decisions", "chose": {"id": key},
                            "why": format!("the take did not reach the game ({why}): not the game's word, due again")}));
                    }
                    Result_::Refused(why) | Result_::Diverged(why) => {
                        let listing = self.listing.as_ref().map(|(_, l)| l);
                        let cost = listing.and_then(|l| {
                            l["decisions"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .find(|r| r["decision"] == json!(key))
                                .and_then(|r| r["cost"].as_f64())
                        });
                        let hold = DecisionHold::Refused {
                            code: why.clone(),
                            at: h,
                            rows: listing.map_or(0, |l| decision_rows_sig(l, &key)),
                            pp: pp_now.unwrap_or(0.0),
                            cost,
                            events: self.events,
                        };
                        d.records.push(json!({"kind": "hold", "by": "pool:decisions", "chose": {"id": key},
                            "why": format!("the game did not take it ({why}): held until {}", if why == "insufficient_political_power" {
                                "the power reaches its cost".to_string()
                            } else {
                                "its rows in the listing or the open events change".to_string()
                            })}));
                        self.held.insert(key.clone(), hold);
                    }
                    Result_::Deferred(_) => {}
                }
                self.pending.remove(&key);
                self.sent.remove(&o.id);
            }
        }
        // a take whose order outlived its own age without an outcome no longer blocks the key
        self.pending.retain(|_, at| h - *at < DAY);
        if !alert {
            return d;
        }
        // a hold ends when the facts it rests on changed (never by the clock)
        if let Some((listed, listing)) = self.listing.clone() {
            let events = self.events;
            let mut freed = Vec::new();
            self.held.retain(|key, hold| match hold.released(key, &listing, listed, pp_now, events) {
                Some(why) => {
                    freed.push(json!({"kind": "release", "by": "pool:decisions", "chose": {"id": key}, "why": why}));
                    false
                }
                None => true,
            });
            d.records.extend(freed);
        }
        // a listing older than a game day is read again (at most once a day, or on the alert)
        let fresh = self.listing.as_ref().is_some_and(|(at, _)| h - *at < DAY);
        if !fresh {
            // the pure read answers next hour; the panel only while it does not
            if !self.state_read(h) && self.listing_due(h) {
                let id = format!("read:decisions:{h}");
                let mut o = Order::new("decisions", id.clone(), DECISIONS_READ, json!({}));
                o.objects = vec!["decisions:panel".into()];
                o.cause = id.clone();
                o.max_age = DAY;
                self.asked = Some((h, id));
                d.orders.push(o);
            }
            return d;
        }
        // only the player's own decisions: the read must vouch for it (the panel shows only the
        // player's; the module read once listed other countries' decisions as enabled). No
        // country-prefix guess: until the read says so, every take is held
        let vouched = self.listing.as_ref().is_some_and(|(_, l)| {
            l["player_only"] == json!(true)
                || l["source"] == json!("panel")
                || l["source"].is_null()
                    && !l["decisions"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|r| r.get("blocked").is_some()))
        });
        if !vouched {
            self.quiet(&mut d, h, "no decision taken: the decisions read does not vouch that its rows are the player's own (player_only is not set; it once offered other countries' decisions as enabled): every take is held until it does".into());
            return d;
        }
        let Some(pp) = self.pp() else {
            self.quiet(
                &mut d,
                h,
                "no political power read (hoi4_economy did not answer)".into(),
            );
            return d;
        };
        let reserve = mem
            .get("politics:reserve")
            .and_then(|v| v["pp"].as_f64())
            .unwrap_or(0.0);
        let listing = self
            .listing
            .as_ref()
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        let rows: Vec<&Value> = listing["decisions"]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let ready = |r: &Value, budget: f64| {
            r["enabled"] == json!(true)
                // the game's own first reason (running, cooldown, in effect, power, trigger)
                && r["blocked"].is_null()
                && !r["active_timer"].as_bool().unwrap_or(false)
                && r["cost"].as_f64().is_none_or(|c| c <= budget + 1e-6)
        };
        let resting = |k: &str| self.held.contains_key(k) || self.pending.contains_key(k);
        let mut why_not: Vec<String> = Vec::new();
        let mut rule_why: Vec<String> = Vec::new();
        // (decision, target, rule id, why)
        let mut pick: Option<(String, Option<String>, Option<String>, String)> = None;
        // the plan's rules, in order
        for (i, rule) in plan["decision_rules"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let key = rule["decision"].as_str().unwrap_or("");
            if key.is_empty() || rule["never"] == json!(true) || resting(key) {
                continue;
            }
            let id = rule["id"]
                .as_str()
                .map_or_else(|| format!("{i}:{key}"), str::to_string);
            if rule["max"]
                .as_u64()
                .is_some_and(|m| self.taken.get(&id).copied().unwrap_or(0) >= m)
            {
                continue;
            }
            match plan_when(mem, &rule["when"], h) {
                Some(true) => {}
                Some(false) => continue,
                None => {
                    // a condition neither the tick nor the core reads is no gate: the decision
                    // is judged by value below like any other
                    rule_why.push(format!("{key}: its when is read by neither the tick nor the core (judged by value)"));
                    continue;
                }
            }
            let target = rule["target"].as_str().map(str::to_string);
            let found = rows.iter().any(|r| {
                r["decision"] == json!(key)
                    && ready(r, pp)
                    && target.as_ref().is_none_or(|t| {
                        r["title"]
                            .as_str()
                            .is_some_and(|x| x.to_lowercase().contains(&t.to_lowercase()))
                            || r["target"] == json!(t)
                    })
            });
            if found {
                pick = Some((
                    key.to_string(),
                    target,
                    Some(id),
                    "the plan's decision rule".into(),
                ));
                break;
            }
        }
        if pick.is_none() {
            for key in plan["decisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if crate::plan_run::decision_forbidden(plan, key) || resting(key) {
                    continue;
                }
                if rows
                    .iter()
                    .any(|r| r["decision"] == json!(key) && ready(r, pp))
                {
                    pick = Some((
                        key.to_string(),
                        None,
                        None,
                        "the plan's decisions list".into(),
                    ));
                    break;
                }
            }
        }
        if pick.is_none() {
            // by value: what the effects give per political power, above the plan's own picks
            let ctx = crate::pick_value::Ctx::from_reads(
                self.economy.as_ref().map_or(&Value::Null, |(_, e)| e),
                None,
                plan,
            )
            .with_states(
                self.own_states
                    .as_ref()
                    .map_or(&[][..], |(_, r)| r.as_slice()),
            );
            let budget = pp - reserve;
            // the income measured between reads with no take in between
            if let Some((at, before)) = self.pp_seen {
                let days = (h - at) as f64 / DAY as f64;
                if days >= 1.0 && self.changed.is_none_or(|c| c <= at) {
                    let x = (pp - before) / days;
                    self.income = Some(self.income.map_or(x, |i| 0.5 * i + 0.5 * x));
                }
            }
            if self.pp_seen.is_none_or(|(at, _)| h - at >= DAY) {
                self.pp_seen = Some((h, pp));
            }
            // the plan's picks' value (factory-years) where the tick's row carries it; unknown is
            // not zero: unread, a take that eats into the reserve waits for the read
            let row = mem.get("politics:reserve").cloned().unwrap_or(Value::Null);
            let picks_value = row["value"].as_f64();
            let value_unknown: Option<String> = if picks_value.is_some() || reserve <= 0.0 {
                self.value_unread_since = None;
                None
            } else if let Some(failed) = row["value_read_failed"].as_str() {
                let since = *self.value_unread_since.get_or_insert(h);
                if h - since >= DAY && self.value_fault_told.is_none_or(|t| h - t >= DAY) {
                    self.value_fault_told = Some(h);
                    d.records.push(json!({"kind": "fault", "by": "pool:decisions", "chose": {"id": "politics:reserve"},
                        "fault": "picks_value_read_unanswered", "code": "read_unanswered",
                        "reason": format!("the read of the plan's picks' value has not answered for {} game hours ({failed}); the plan stands as the prior and decisions that would eat into its reserve wait", h - since),
                        "why": format!("the read of the plan's picks' value has not answered for {} game hours: {failed}", h - since)}));
                }
                Some(format!(
                    "the picks' value is unread ({failed}){}",
                    if h - since >= DAY {
                        "; the plan stands as the prior"
                    } else {
                        "; read again next hour"
                    }
                ))
            } else {
                self.value_unread_since = None;
                let unpriced: Vec<String> = row["unpriced"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i.as_str().map(str::to_string))
                    .collect();
                Some(if unpriced.is_empty() {
                    "the picks' value is being read".to_string()
                } else {
                    format!("the picks' value is not priced ({} price nothing the model reads); the plan stands as the prior", unpriced.join(", "))
                })
            };
            // the income: measured between reads, else a daily gain a read carries
            let (income, income_from) = match self.income.filter(|i| *i > 0.0) {
                Some(i) => (Some(i), "measured between reads"),
                None => match econ_gain(self.economy.as_ref().map(|(_, e)| e)) {
                    Some(i) => (Some(i), "the economy read's daily gain"),
                    None => (None, "unmeasured: no read carries the daily gain and no two reads a day apart without a take yet"),
                },
            };
            // a decision the plan's rules time is left to them while every rule of it is known
            // not to hold now (its date, its condition) or used up; a rule nobody can read is a
            // prior, and its decision is judged by value
            let rules_of = |key: &str| -> Vec<&Value> {
                plan["decision_rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| r["decision"] == json!(key))
                    .collect()
            };
            let left_to_rules = |key: &str| {
                let rs = rules_of(key);
                !rs.is_empty()
                    && rs.iter().enumerate().all(|(i, r)| {
                        let id = r["id"]
                            .as_str()
                            .map_or_else(|| format!("{i}:{key}"), str::to_string);
                        r["max"]
                            .as_u64()
                            .is_some_and(|m| self.taken.get(&id).copied().unwrap_or(0) >= m)
                            || plan_when(mem, &r["when"], h) == Some(false)
                    })
            };
            let mut best: Option<(f64, String, String, f64, f64)> = None;
            let mut short: Vec<String> = Vec::new();
            let mut worth_left = false;
            for r in &rows {
                let key = r["decision"].as_str().unwrap_or("");
                if !key.is_empty() && left_to_rules(key) && r["enabled"] == json!(true) {
                    why_not.push(format!("{key}: left to the plan's rules (none holds now)"));
                }
                // a decision the game holds back only for the power is weighed like an enabled
                // one (it goes to the worth-taking-when-the-power-pays list)
                let for_power = r["blocked"] == json!("political_power");
                let open = r["enabled"] == json!(true) || for_power;
                if open && !key.is_empty() {
                    // an offered decision passed over says why in the row
                    if crate::plan_run::decision_forbidden(plan, key) {
                        why_not.push(format!("{key}: never taken (the plan's rule)"));
                    } else if resting(key) {
                        why_not.push(format!("{key}: waiting on its last order"));
                    }
                }
                if key.is_empty()
                    || left_to_rules(key)
                    || crate::plan_run::decision_forbidden(plan, key)
                    || resting(key)
                    || !open
                    || !(r["blocked"].is_null() || for_power)
                    || r["active_timer"].as_bool().unwrap_or(false)
                {
                    continue;
                }
                // not worthless when the model lacks what it does: unpriced, with the effects named
                let unpriced = |priced: &str| {
                    let names = crate::pick_value::named(&r["effects"]);
                    format!(
                        "{key}: unpriced{priced} (effects {})",
                        if names.is_empty() {
                            "not read".to_string()
                        } else {
                            names.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
                        }
                    )
                };
                let Some((value, terms, unvalued)) =
                    crate::pick_value::value(&r["effects"], &ctx, plan)
                else {
                    why_not.push(unpriced(""));
                    continue;
                };
                if value <= 0.0 {
                    // a priced cost against an unpriced gain (a decision that occupies factories
                    // for slots or a state's construction speed) is not a verdict
                    if unvalued.is_empty() {
                        why_not.push(format!("{key}: worth {value:+.1} factory-years against its cost of {:.0} political power ({})", r["cost"].as_f64().unwrap_or(0.0), terms.join(", ")));
                    } else {
                        why_not.push(unpriced(&format!(
                            ": its priced part {value:+.1} factory-years ({}) against {}",
                            terms.join(", "),
                            unvalued.join(", ")
                        )));
                    }
                    continue;
                }
                let cost = r["cost"].as_f64().unwrap_or(0.0);
                if cost > pp + 1e-6 {
                    short.push(format!("{key} ({cost:.0} power, {value:+.1})"));
                    continue;
                }
                // power the plan's picks are saving for: the take delays them by what it spends
                // below the reserve over the income; it is taken when its value beats what the
                // delay costs the picks (their value for the days lost), said in the row
                let into = (cost - budget.max(0.0)).max(0.0);
                let delay = if into <= 0.0 {
                    String::new()
                } else if let Some(why) = &value_unknown {
                    why_not.push(format!("{key}: worth {value:+.1} factory-years, held: it would spend {into:.0} of the {reserve:.0} the plan's next pick saves for and {why}"));
                    continue;
                } else if income.is_none() {
                    why_not.push(format!("{key}: worth {value:+.1} factory-years, held: it would spend {into:.0} of the {reserve:.0} the plan's next pick saves for and the power income is {income_from}"));
                    continue;
                } else {
                    let days = income.map(|i| into / i);
                    let lost = match (days, picks_value) {
                        (Some(dd), Some(pv)) => Some(pv * dd / 365.0),
                        _ => None,
                    };
                    if let Some(lost) = lost.filter(|l| *l >= value) {
                        worth_left = true;
                        why_not.push(format!("{key}: worth {value:+.1} factory-years, but it delays the plan's next pick {:.0} days, worth {lost:.1}", days.unwrap_or(0.0)));
                        continue;
                    }
                    format!("; it delays the plan's next pick by {} ({into:.0} of the {reserve:.0} it saves for{})",
                        days.map_or(String::new(), |dd| format!("{dd:.0} days at {:.2} a day, income {income_from}", income.unwrap_or(0.0))),
                        lost.map_or(String::new(), |l| format!(", the delay worth {l:.1} factory-years")))
                };
                let per = value / cost.max(1.0);
                if best.as_ref().is_none_or(|b| per > b.0) {
                    best = Some((
                        per,
                        key.to_string(),
                        format!("{}{delay}", terms.join(", ")),
                        value,
                        cost,
                    ));
                }
            }
            if !short.is_empty() {
                why_not.push(format!(
                    "worth taking when the power pays: {} ({budget:.0} free above the plan's next pick's {reserve:.0})",
                    short.join(", ")
                ));
            }
            self.worth_untaken = Some(worth_left && best.is_none());
            if let Some((_, key, terms, value, cost)) = best {
                pick = Some((key, None, None, format!(
                    "by value: {value:+.1} factory-years for {cost:.0} political power ({terms}); {:.0} free above the plan's next pick's {reserve:.0}",
                    pp - reserve
                )));
            }
        }
        let Some((key, target, rule, why)) = pick else {
            // the decisions judged not worth taking are a decision made: said once per change
            // of the rows
            let declined: Vec<&String> = why_not
                .iter()
                .filter(|w| w.contains(": worth ") && !w.contains("delays"))
                .collect();
            let sig = owners::signature(
                &rows
                    .iter()
                    .map(|r| format!("{}|{}|{}", r["decision"], r["enabled"], r["blocked"]))
                    .collect::<Vec<_>>(),
            );
            if !declined.is_empty() && self.declined_sig != Some(sig) {
                self.declined_sig = Some(sig);
                for w in &declined {
                    d.records.push(json!({"kind": "decline", "by": "pool:decisions", "chose": {"id": w.split(':').next().unwrap_or("")},
                        "why": format!("declined: {w}")}));
                }
            }
            if self.worth_untaken.is_none() {
                self.worth_untaken = Some(false);
            }
            // the verdict for the idle measure: declined by value (the best option's worth), or
            // nothing open to it
            let best = why_not
                .iter()
                .filter_map(|w| worth_of(w))
                .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.max(v))));
            self.watch
                .judged(best.map_or(Verdict::NoRoom, Verdict::Declined));
            // what the value judged first (each with its numbers), then the rules
            let shown: Vec<String> = why_not.iter().take(8).cloned().collect();
            let offered = rows.iter().filter(|r| r["enabled"] == json!(true)).count();
            self.quiet(&mut d, h, format!(
                "no decision taken: {} offered, {offered} enabled, {pp:.0} power ({reserve:.0} held for the plan's next pick{}): {}{}",
                rows.len(),
                {
                    let picks: Vec<String> = mem.get("politics:reserve").and_then(|v| v["picks"].as_array().cloned()).unwrap_or_default()
                        .iter().filter_map(|p| p.as_str().map(str::to_string)).collect();
                    if picks.is_empty() { String::new() } else { format!(" by the tick's politics lane: {}", picks.join("; ")) }
                },
                if shown.is_empty() { "none enabled is affordable and unheld".to_string() } else { shown.join("; ") },
                if rule_why.is_empty() { String::new() } else { format!("; rules: {}", rule_why.iter().take(4).cloned().collect::<Vec<_>>().join("; ")) }
            ));
            return d;
        };
        let mut args = json!({"decision": key});
        if let Some(t) = &target {
            args["target"] = json!(t);
        }
        let id = format!("take:{key}");
        let mut o = Order::new("decisions", id.clone(), "hoi4_decision_take", args);
        o.objects = vec![format!("decision:{key}")];
        o.cause = format!("{h}:{key}");
        o.max_age = DAY;
        let read_cost = rows
            .iter()
            .find(|r| r["decision"] == json!(key))
            .and_then(|r| r["cost"].as_f64())
            .unwrap_or(0.0);
        self.sent_pp.insert(id.clone(), (pp, read_cost));
        self.sent.insert(id, (key.clone(), rule));
        // no second take of it until the outcome
        self.pending.insert(key.clone(), h);
        d.records
            .push(json!({"kind": "choose", "by": "pool:decisions",
            "chose": {"id": key, "order": "hoi4_decision_take", "target": target}, "why": why}));
        d.orders.push(o);
        self.watch.judged(Verdict::Acted);
        d
    }
}

// ---------------------------------------------------------------------------------------------
// Officer corps

/// Officer corps spirits, on the game's modify_officer_corps alert: every empty spirit slot of a
/// branch is filled from the spirits its category offers (hoi4_officer_corps_state: a pure read,
/// spirits per slot with the modifiers and prices of their scripts). The plan's `officer_corps`
/// rows rank first (a date in a row's `when` is kept only with `when_strict`; other terms are the
/// plan's preferred moment, a prior the core does not read); else each spirit is valued by its
/// modifiers (owners::modifier_points, `value.doctrine_weights`) times the stake of the targets
/// the branch's experience serves, per experience point. The best of a branch is taken when the
/// experience above the reserve the tick holds (`xp:reserve`) pays for it, else the branch saves
/// for it. One order per branch at a time (the spend changes the experience). A refused spirit is
/// held until what refused it changed: the experience grew (too little experience), else the
/// spirits taken or the slot's offer changed.
#[derive(Default)]
pub struct OfficerCorpsLane {
    /// the read (hour, body)
    read: Option<(GameHour, Value)>,
    /// the doctrines read (the options the same experience could buy)
    doctrines: Option<Value>,
    /// an outcome came since the last read (the next one is due at once)
    stale: bool,
    /// spirit -> (refusal code, what frees it)
    held: HashMap<String, (String, SpiritHold)>,
    /// order id -> (spirit, branch, experience at sending)
    sent: HashMap<String, (String, String, f64)>,
    /// branch -> hour of the order out
    waiting: HashMap<String, GameHour>,
    alert_since: Option<GameHour>,
    told: Option<GameHour>,
    gate: Gate,
    watch: IdleWatch,
    /// branch -> hour its saving was last said
    saving_told: HashMap<String, GameHour>,
    /// refused doctrine options: owners::held_key -> the dependency signature at the refusal
    doc_held: HashMap<String, u64>,
    /// order id -> (doctrine id, its dependency signature)
    doc_sent: HashMap<String, (String, u64)>,
    /// folder -> hour its verdict row was last written (one row a game day per folder)
    doc_told: HashMap<String, GameHour>,
    /// hoi4_economy (hour, body): the factories the value model prices a spirit's modifiers by
    economy: Option<(GameHour, Value)>,
}

/// What frees a refused spirit.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SpiritHold {
    /// too little experience: the branch's experience at the refusal (more frees it)
    Experience(f64),
    /// any other refusal: the signature of the spirits taken and its slot's offer
    Facts(u64),
}

const OFFICER_READ: &str = "hoi4_officer_corps_state";
/// The core memory row of the trucks the supply hubs' wanted motorisation takes.
pub const HUB_TRUCKS: &str = "logistics:hub_trucks";
const OFFICER_ALERT: &str = "modify_officer_corps";
/// The game's alert that a doctrine can be unlocked.
const DOCTRINES_ALERT: &str = "doctrines_available";
/// The waiting key of the one doctrine order out (the input route takes one pick at a time).
const DOCTRINE_WAIT: &str = "doctrine";

/// A spirit name or key as compared with a plan row (case, spaces and punctuation ignored).
fn spirit_norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The spirit window's slot index of each category of the officer corps read (`slots`, in the
/// order of common/idea_tags, as the view draws them): its place among its branch's categories
/// that offer a spirit; None for a category offering none, which the view does not draw (the
/// air branch's academy category has no spirits in the install, so its first drawn slot holds
/// the air force spirits: counting it sent those to air:1 and the command spirits to air:2,
/// which refused spirit_unknown and slot_missing in every war bed). Pure.
fn spirit_window_indices(slots: &[Value]) -> Vec<Option<usize>> {
    let mut next: HashMap<String, usize> = HashMap::new();
    slots
        .iter()
        .map(|slot| {
            if slot["offered"].as_array().is_none_or(|o| o.is_empty()) {
                return None;
            }
            let n = next
                .entry(slot["branch"].as_str().unwrap_or("army").to_string())
                .or_insert(0);
            *n += 1;
            Some(*n - 1)
        })
        .collect()
}

/// The doctrine folder whose targets a branch's experience serves.
fn branch_folder(branch: &str) -> &'static str {
    match branch {
        "navy" => "naval",
        "air" => "air",
        _ => "land",
    }
}

impl OfficerCorpsLane {
    fn quiet(&mut self, d: &mut Decision, hour: GameHour, why: String) {
        if self.told.is_none_or(|t| hour - t >= DAY) {
            self.told = Some(hour);
            d.records
                .push(json!({"kind": "hold", "by": "pool:officer_corps",
                "chose": {"id": "officer_corps"}, "why": why}));
        }
    }
    /// What a non-experience refusal of `spirit` rests on: every slot's taken spirits and the
    /// offer of its own slot.
    fn sig(read: &Value, spirit: &str) -> u64 {
        let taken: Vec<String> = read["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| s["taken"].to_string())
            .collect();
        let offer: Vec<String> = read["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| {
                s["offered"]
                    .as_array()
                    .is_some_and(|o| o.iter().any(|x| x["spirit"] == json!(spirit)))
            })
            .map(|s| s["offered"].to_string())
            .collect();
        owners::signature(&(taken, offer))
    }
    fn xp(read: &Value, branch: &str) -> Option<f64> {
        read["experience"][branch].as_f64()
    }
}

impl Lane for OfficerCorpsLane {
    fn name(&self) -> &'static str {
        "officer_corps"
    }
    fn sections(&self) -> &[&'static str] {
        &["alerts"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.gate.asking(pic.hour)
            || (self.gate.owns()
                && (alert_up(pic, OFFICER_ALERT)
                    || alert_up(pic, DOCTRINES_ALERT)
                    || !self.waiting.is_empty()))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let alert = alert_up(pic, OFFICER_ALERT) || alert_up(pic, DOCTRINES_ALERT);
        if self.gate.owns()
            && alert
            && (self.stale
                || self.read.as_ref().is_none_or(|(at, _)| {
                    pic.hour - *at >= DAY || self.alert_since.is_some_and(|s| s > *at)
                }))
        {
            // the doctrines the same experience could buy, judged on one scale with the spirits
            let (tool, args) = owners::doctrines_read();
            let mut v = vec![
                (OFFICER_READ.to_string(), json!({})),
                (tool.to_string(), args),
            ];
            // the factories the value model prices a spirit by, once a game day
            if self
                .economy
                .as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY)
            {
                v.push((ECONOMY.to_string(), json!({})));
            }
            v
        } else {
            Vec::new()
        }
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
        if !self.gate.set(plan, "officer_corps", pic.hour) {
            return d;
        }
        let h = pic.hour;
        let alert = alert_up(pic, OFFICER_ALERT);
        if alert {
            self.alert_since.get_or_insert(h);
        } else {
            self.alert_since = None;
        }
        d.records.extend(
            self.watch
                .see(pic, OFFICER_ALERT, "officer_corps", true, None),
        );
        if let Some(b) = pic.extra(OFFICER_READ, &json!({})) {
            self.read = Some((h, b.clone()));
            self.stale = false;
        }
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((h, e.clone()));
        }
        {
            let (tool, args) = owners::doctrines_read();
            if let Some(b) = pic.extra(tool, &args) {
                self.doctrines = Some(b.clone());
            }
        }
        for o in outcomes {
            if let Some((doctrine, dep)) = self.doc_sent.get(&o.id).cloned() {
                if matches!(o.result, Result_::Pending) {
                    continue;
                }
                d.records
                    .extend(self.doctrine_outcome(&o.result, &doctrine, dep));
                self.doc_sent.remove(&o.id);
                self.waiting.remove(DOCTRINE_WAIT);
                self.stale = true;
                continue;
            }
            let Some((spirit, branch, xp_at)) = self.sent.get(&o.id).cloned() else {
                continue;
            };
            match &o.result {
                Result_::Pending => continue,
                Result_::Refused(code) | Result_::Diverged(code)
                    if due_again(&o.result).is_some() =>
                {
                    d.records.push(json!({"kind": "retry", "by": "pool:officer_corps", "chose": {"id": spirit},
                        "why": format!("the pick did not reach the game ({code}): not the game's word, due again")}));
                }
                Result_::Refused(code) | Result_::Diverged(code) => {
                    let hold = if code == "insufficient_experience" {
                        SpiritHold::Experience(xp_at)
                    } else {
                        SpiritHold::Facts(
                            self.read.as_ref().map_or(0, |(_, r)| Self::sig(r, &spirit)),
                        )
                    };
                    d.records.push(json!({"kind": "hold", "by": "pool:officer_corps", "chose": {"id": spirit},
                        "why": format!("the game did not take it ({code}): held until {}", if code == "insufficient_experience" {
                            "the experience grows"
                        } else {
                            "the spirits taken or its slot's offer change"
                        })}));
                    self.held.insert(spirit.clone(), (code.clone(), hold));
                }
                Result_::Applied | Result_::Deferred(_) => {}
            }
            self.waiting.remove(&branch);
            self.sent.remove(&o.id);
            self.stale = true;
        }
        self.waiting.retain(|_, at| h - *at < DAY);
        // a pool that waits says so once a game day (a countable row: the pool is watched, not idle)
        if !alert {
            self.quiet(&mut d, h, "the game's modify_officer_corps alert is down: no spirit the experience pays is offered".into());
            if !self.stale {
                self.doctrines_step(&mut d, h, mem, plan, &serde_json::Map::new());
            }
            return d;
        }
        // after an outcome the experience and the slots changed: decide on the next read only
        if self.stale {
            return d;
        }
        let Some((_, read)) = self.read.clone() else {
            return d;
        };
        // a hold ends when the fact it rests on changed
        let mut freed = Vec::new();
        self.held.retain(|spirit, (code, hold)| {
            let why = match *hold {
                SpiritHold::Experience(was) => {
                    let branch = read["slots"].as_array().into_iter().flatten()
                        .find(|s| s["offered"].as_array().is_some_and(|o| o.iter().any(|x| x["spirit"] == json!(spirit))))
                        .and_then(|s| s["branch"].as_str())
                        .unwrap_or("army");
                    Self::xp(&read, branch)
                        .filter(|xp| *xp > was + 1e-6)
                        .map(|xp| format!("the {branch} experience grew from {was:.1} to {xp:.1} since the refusal"))
                }
                SpiritHold::Facts(sig) => (Self::sig(&read, spirit) != sig)
                    .then(|| format!("the spirits taken or its slot's offer changed since the refusal ({code})")),
            };
            match why {
                Some(why) => {
                    freed.push(json!({"kind": "release", "by": "pool:officer_corps", "chose": {"id": spirit}, "why": why}));
                    false
                }
                None => true,
            }
        });
        d.records.extend(freed);
        if read["slots"]
            .as_array()
            .is_none_or(|a| a.iter().all(|s| s["taken"].is_null()))
        {
            self.quiet(&mut d, h, "the officer corps read shows no slot or no taken spirits (unreadable): nothing is picked blind".into());
            return d;
        }
        let rows: Vec<&Value> = plan["officer_corps"]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let weights = plan["value"]["doctrine_weights"].as_object();
        let reserve_of = |branch: &str| {
            mem.get("xp:reserve")
                .and_then(|r| r[branch].as_f64())
                .or_else(|| plan["manage"]["xp_reserve"][branch].as_f64())
                .unwrap_or(0.0)
        };
        let mut why_not: Vec<String> = Vec::new();
        // spirit -> its value per experience point on the doctrine points (the doctrine comparison)
        let mut points_score: std::collections::BTreeMap<String, f64> = Default::default();
        let ctx = self
            .economy
            .as_ref()
            .map(|(_, e)| crate::pick_value::Ctx::from_reads(e, None, plan));
        // (branch) -> best (rank, score, spirit, slot arg, category, cost, why)
        let mut best: std::collections::BTreeMap<String, SpiritPick> = Default::default();
        let slots: Vec<Value> = read["slots"].as_array().cloned().unwrap_or_default();
        let indices = spirit_window_indices(&slots);
        for (slot, k) in slots.iter().zip(indices) {
            let branch = slot["branch"].as_str().unwrap_or("army").to_string();
            let category = slot["slot"].as_str().unwrap_or("").to_string();
            // a category offering no spirit is not drawn in the view and takes no slot
            let Some(k) = k else {
                continue;
            };
            if slot["taken"].as_array().is_none_or(|t| !t.is_empty()) {
                continue;
            }
            let stake: f64 = owners::targets(plan)
                .iter()
                .filter(|t| owners::folder_serves(branch_folder(&branch), &t.kind))
                .map(|t| t.weight * owners::urgency(t, h))
                .sum();
            for o in slot["offered"].as_array().into_iter().flatten() {
                let key = o["spirit"].as_str().unwrap_or("");
                if key.is_empty() || self.held.contains_key(key) {
                    continue;
                }
                let cost = o["cost"].as_f64().unwrap_or(f64::INFINITY);
                let name = o["name"].as_str().unwrap_or("");
                let row = rows.iter().position(|r| {
                    r["spirit"].as_str().is_some_and(|w| {
                        let w = spirit_norm(w);
                        w == spirit_norm(key) || (!name.is_empty() && w == spirit_norm(name))
                    }) && (r["when_strict"] != json!(true)
                        || plan_when(mem, &r["when"], h) == Some(true))
                });
                // the slot is where the read places the spirit, never the plan row's own slot
                // (a plan written for another install named air:1 for spirits of air:0)
                let slot_arg = format!("{branch}:{k}");
                let (rank, score, why) = match row {
                    Some(i) => (3u8, -(i as f64), "the plan's officer corps row".to_string()),
                    None => {
                        let m = o["modifiers"].as_object();
                        let points = m.map_or(0.0, |m| owners::modifier_points(m, weights));
                        // the decisions' value model (factory-years of the modifiers held for the
                        // horizon, the army's fighting worth priced as the military output it
                        // replaces): the one model political power and experience are both
                        // spent by; the doctrine points stay the scale a doctrine is weighed on
                        let priced = ctx.as_ref().and_then(|c| {
                            crate::pick_value::value(
                                &json!({"parts": [{"modifiers": o["modifiers"].clone()}]}),
                                c,
                                plan,
                            )
                        });
                        let worth = priced.as_ref().map(|p| p.0).filter(|v| *v > 0.0);
                        if !cost.is_finite() || (points <= 0.0 && worth.is_none()) {
                            let unread = match (&ctx, &priced) {
                                (None, _) => "; factory-years unknown: no economy read".to_string(),
                                (_, Some((v, _, un))) if !un.is_empty() => format!(
                                    "; {v:+.2} factory-years, not valued: {}",
                                    un.join(", ")
                                ),
                                (_, Some((v, _, _))) => format!("; {v:+.2} factory-years"),
                                (_, None) => "; no modifier the value model prices".to_string(),
                            };
                            why_not.push(format!("{key}: nothing in its script is valued ({points:+.3} doctrine points{unread})"));
                            continue;
                        }
                        let value = if stake > 0.0 { stake * points } else { points };
                        points_score.insert(
                            key.to_string(),
                            if points > 0.0 {
                                value / cost.max(1.0)
                            } else {
                                0.0
                            },
                        );
                        // a spirit whose script has an available/visible trigger the read does
                        // not evaluate comes after every spirit without one: its pick was the
                        // order the game ignored and polled 3 s for, again and again (a recorded
                        // war bed: 15 officer corps orders, 42-55 s of the shared input)
                        let conditional = o["conditional"] == json!(true);
                        match worth {
                            // priced by the value model: ranked on it, above a spirit only the
                            // doctrine points see
                            Some(fy) => (if conditional { 0 } else { 2 }, fy / cost.max(1.0), format!(
                                "by value: {fy:.2} factory-years for {cost:.0} {branch} experience ({}); {points:.3} doctrine points",
                                priced.as_ref().map(|p| p.1.join(", ")).unwrap_or_default())),
                            None => (if conditional { 0 } else { 1 }, value / cost.max(1.0), format!(
                                "by value: {points:.3} modifier points{} for {cost:.0} {branch} experience ({})",
                                if stake > 0.0 { format!(" x stake {stake:.3} of the targets the {branch} experience serves") } else { String::new() },
                                owners::DOCTRINE_SCALE)),
                        }
                    }
                };
                let better = best.get(&branch).is_none_or(|b| (rank, score) > (b.0, b.1));
                if better {
                    best.insert(
                        branch.clone(),
                        (
                            rank,
                            score,
                            key.to_string(),
                            slot_arg,
                            category.clone(),
                            cost,
                            why,
                        ),
                    );
                }
            }
        }
        // one scale for the experience: a spirit chosen by value is weighed against the best
        // doctrine the same experience buys (value per experience point, owners::DOCTRINE_SCALE);
        // the better of the two gets the experience, and the spirit that wins has its price
        // kept back from the doctrine fill (`xp:spirit_first`)
        let mut spirit_first = serde_json::Map::new();
        let mut declined_best: Option<f64> = None;
        best.retain(|branch, (rank, score, spirit, _, _, cost, _)| {
            let doctrine = self.doctrines.as_ref().and_then(|r| owners::best_doctrine_per_xp(r, branch, plan, h));
            // a spirit is weighed against the doctrine on the doctrine points (a spirit only the
            // value model prices counts 0 there: a doctrine offered comes first, and with every
            // doctrine slot filled the spirit takes the experience)
            let on_points = points_score.get(spirit.as_str()).copied().unwrap_or(*score);
            match doctrine {
                Some((id, per, dcost)) if *rank <= 2 && per > on_points => {
                    declined_best = Some(declined_best.map_or(on_points, |x: f64| x.max(on_points)));
                    let line = format!("{branch}: the experience goes to the doctrine {id} ({per:.4} per point for {dcost:.0}) before the spirit {spirit} ({on_points:.4} per point for {cost:.0}; {})", owners::DOCTRINE_SCALE);
                    if self.saving_told.get(branch).is_none_or(|t| h - *t >= DAY) {
                        self.saving_told.insert(branch.clone(), h);
                        d.records.push(json!({"kind": "hold", "by": "pool:officer_corps", "chose": {"id": spirit.clone()}, "why": line.clone()}));
                    }
                    why_not.push(line);
                    false
                }
                other => {
                    spirit_first.insert(branch.clone(), json!({"spirit": spirit.clone(), "cost": *cost,
                        "against": other.map(|(id, per, _)| json!({"doctrine": id, "per_point": per}))}));
                    true
                }
            }
        });
        d.writes.push(MemoryWrite {
            key: "xp:spirit_first".into(),
            value: Value::Object(spirit_first.clone()),
        });
        // the pick goes by the input route (seconds of the whole server): one at a time, the
        // best branch first, the rest wait for its verdict
        let mut best: Vec<_> = best.into_iter().collect();
        best.sort_by(|a, b| {
            (b.1 .0, b.1 .1)
                .partial_cmp(&(a.1 .0, a.1 .1))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (branch, (rank, score, spirit, slot_arg, category, cost, why)) in best {
            if self.waiting.contains_key(&branch) {
                continue;
            }
            if !self.waiting.is_empty() || !d.orders.is_empty() {
                why_not.push(format!("{branch}: {spirit} waits for the verdict of the pick out (the input route takes one at a time)"));
                continue;
            }
            let xp = Self::xp(&read, &branch).unwrap_or(0.0);
            let reserve = reserve_of(&branch);
            if xp - reserve + 1e-6 < cost {
                declined_best = Some(declined_best.map_or(score, |x: f64| x.max(score)));
                let kept_for: Vec<String> = mem
                    .get("xp:reserve")
                    .and_then(|r| r["for"][branch.as_str()].as_array().cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect();
                let kept_for = if kept_for.is_empty() {
                    String::new()
                } else {
                    format!(" for {}", kept_for.join(", "))
                };
                let line = format!("{branch}: saves for {spirit} ({why}): costs {cost:.0}, {xp:.1} held, {reserve:.0} kept back{kept_for}");
                // a saving branch is said once a game day, each branch on its own
                if self.saving_told.get(&branch).is_none_or(|t| h - *t >= DAY) {
                    self.saving_told.insert(branch.clone(), h);
                    d.records.push(json!({"kind": "hold", "by": "pool:officer_corps", "chose": {"id": spirit}, "why": line.clone()}));
                }
                why_not.push(line);
                continue;
            }
            let id = format!("officer:{slot_arg}:{spirit}");
            let mut o = Order::new(
                "officer_corps",
                id.clone(),
                "hoi4_officer_corps",
                json!({"slot": slot_arg, "spirit": spirit}),
            );
            o.objects = vec![format!("slot:officer:{category}")];
            o.cause = format!("{}:{spirit}", Self::sig(&read, &spirit));
            o.value = score;
            o.facts = vec!["alerts".into()];
            o.max_age = DAY;
            self.sent.insert(id, (spirit.clone(), branch.clone(), xp));
            self.waiting.insert(branch.clone(), h);
            d.records.push(json!({"kind": "choose", "by": "pool:officer_corps",
                "chose": {"id": spirit, "objects": [format!("slot:officer:{category}")], "order": "hoi4_officer_corps",
                          "rank": rank, "value": score},
                "why": format!("{why}; {xp:.1} {branch} experience, {reserve:.0} kept back")}));
            d.orders.push(o);
        }
        // the verdict for the idle measure: an order out, declined by value (the experience saved
        // or given to a doctrine), or no spirit open
        self.watch
            .judged(if !d.orders.is_empty() || !self.waiting.is_empty() {
                Verdict::Acted
            } else {
                declined_best.map_or(Verdict::NoRoom, Verdict::Declined)
            });
        if d.orders.is_empty() && self.waiting.is_empty() {
            let shown: Vec<String> = why_not.iter().take(6).cloned().collect();
            self.quiet(
                &mut d,
                h,
                format!(
                    "no spirit picked: {}",
                    if shown.is_empty() {
                        "no empty slot offers a spirit not held".to_string()
                    } else {
                        shown.join("; ")
                    }
                ),
            );
        }
        self.doctrines_step(&mut d, h, mem, plan, &spirit_first);
        d
    }
}

impl OfficerCorpsLane {
    /// The verdict on a doctrine order out: a refusal the game gave is held until the folder's
    /// grand doctrine, its slot's offer or the price change (owners::Doctrines::dependency); a
    /// refusal that never reached the game is due again.
    fn doctrine_outcome(&mut self, result: &Result_, doctrine: &str, dep: u64) -> Vec<Value> {
        match result {
            Result_::Refused(code) | Result_::Diverged(code) if due_again(result).is_some() => {
                vec![json!({"kind": "retry",
                "by": "pool:doctrines", "chose": {"id": doctrine},
                "why": format!("the adoption did not reach the game ({code}): not the game's word, due again")})]
            }
            Result_::Refused(code) | Result_::Diverged(code) => {
                self.doc_held
                    .insert(owners::held_key("doctrines", doctrine), dep);
                vec![
                    json!({"kind": "hold", "by": "pool:doctrines", "chose": {"id": doctrine},
                    "why": format!("the game did not adopt it ({code}): held until the folder's grand doctrine, its slot's offer or its price change; the slot takes its next option")}),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// THE DOCTRINE OWNER of the core: every folder of the doctrines read (land, naval, air and
    /// any a mod adds) gets a verdict a game day from owners::Doctrines: the plan's doctrine rows
    /// first (rank 3), its doctrine_defaults (rank 2), else each option valued by its modifiers
    /// times the stake of the targets the folder's experience serves. The experience kept back is
    /// the tick's reserve (`xp:reserve`: the plan's template and design spends) plus the price of
    /// the spirit that beat the best doctrine per point (`spirit_first`): experience goes to the
    /// best value of the two, never to whichever lane runs first. A folder that cannot be scored
    /// is a fault row. One adoption out at a time (the input route).
    fn doctrines_step(
        &mut self,
        d: &mut Decision,
        h: GameHour,
        mem: &dyn Memory,
        plan: &Value,
        spirit_first: &serde_json::Map<String, Value>,
    ) {
        let Some(read) = self.doctrines.clone() else {
            return;
        };
        let words = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        };
        if words(&plan["manage"]["off"])
            .iter()
            .any(|r| r == "doctrines")
        {
            return;
        }
        let mut reserve = std::collections::BTreeMap::new();
        for kind in ["army", "navy", "air"] {
            let base = mem
                .get("xp:reserve")
                .and_then(|r| r[kind].as_f64())
                .or_else(|| plan["manage"]["xp_reserve"][kind].as_f64())
                .unwrap_or(0.0);
            let spirit = spirit_first
                .get(kind)
                .and_then(|s| s["cost"].as_f64())
                .unwrap_or(0.0);
            reserve.insert(kind.to_string(), base + spirit);
        }
        let rows: std::collections::BTreeSet<String> = plan["doctrines"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|r| {
                ["subdoctrine", "doctrine", "grand_doctrine"]
                    .map(|k| r[k].as_str().unwrap_or("").to_string())
            })
            .filter(|id| !id.is_empty())
            .collect();
        let preferred: std::collections::BTreeMap<String, Vec<String>> = plan["doctrine_defaults"]
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), words(v))).collect())
            .unwrap_or_default();
        // a plan row that replaces a folder's grand doctrine (the start doctrine swapped for the
        // plan's): first, once the folder's experience above the reserve pays the row's price;
        // the swap is not offered by the read (its catalogue lists grand doctrines only for an
        // empty folder), so the row's price stands for the game's
        if self.waiting.is_empty() && d.orders.is_empty() && !self.stale {
            for r in plan["doctrines"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["replace"] == json!(true))
            {
                let Some(grand) = r["grand_doctrine"].as_str().filter(|g| !g.is_empty()) else {
                    continue;
                };
                let name = match r["folder"].as_str().unwrap_or("land") {
                    "navy" => "naval",
                    f => f,
                };
                let Some(folder) = read["folders"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|f| f["folder"] == json!(name))
                else {
                    continue;
                };
                let now_grand = folder["grand_doctrine"]["id"]
                    .as_str()
                    .or(folder["grand_doctrine"].as_str())
                    .unwrap_or("");
                if now_grand.is_empty() || now_grand == grand {
                    continue;
                }
                let dep = owners::signature(&(now_grand.to_string(), grand.to_string()));
                if owners::is_held(&self.doc_held, "doctrines", grand, dep) {
                    continue;
                }
                let xp = owners::Doctrines::experience(&read, folder);
                let kind = owners::xp_kind(name);
                let keep = reserve.get(kind).copied().unwrap_or(0.0);
                let cost = r["xp"].as_f64().unwrap_or(0.0);
                let slot = format!("slot:doctrine:{name}:grand");
                let why = format!("{name}: the plan's row replaces the grand doctrine {now_grand} by {grand} for {cost:.0} of {xp:.0} experience ({keep:.0} kept back)");
                if xp - keep + 1e-6 < cost {
                    if self.doc_told.get(name).is_none_or(|t| h - *t >= DAY) {
                        self.doc_told.insert(name.to_string(), h);
                        d.records.push(json!({"kind": "hold", "by": "pool:doctrines", "chose": {"id": grand, "objects": [slot]},
                            "why": format!("{why}: waits for experience")}));
                    }
                    continue;
                }
                let mut order = Order::new(
                    "officer_corps",
                    format!("doctrine:{grand}"),
                    "hoi4_doctrine_adopt",
                    json!({"doctrine": grand, "replace": true}),
                );
                order.objects = vec![slot.clone()];
                order.cause = format!("{slot}:{grand}");
                order.facts = vec!["alerts".into()];
                order.max_age = DAY;
                self.doc_sent
                    .insert(order.id.clone(), (grand.to_string(), dep));
                self.waiting.insert(DOCTRINE_WAIT.to_string(), h);
                self.doc_told.insert(name.to_string(), h);
                d.records.push(json!({"kind": "choose", "by": "pool:doctrines",
                    "chose": {"id": grand, "objects": [slot], "order": "hoi4_doctrine_adopt", "rank": 3}, "why": why}));
                d.orders.push(order);
                break;
            }
        }
        let owner = owners::Doctrines {
            held: &self.doc_held,
            reserve,
            rows,
            preferred,
        };
        let (tool, args) = owners::doctrines_read();
        let pic = owners::picture_with(h, &[((tool, args), read)]);
        let mut sent = false;
        for sv in owner.verdicts(&pic, plan) {
            let folder = sv.slot.split(':').nth(2).unwrap_or("").to_string();
            let take = match &sv.verdict {
                owners::Verdict::Take { choice, .. }
                    if !sent && self.waiting.is_empty() && d.orders.is_empty() && !self.stale =>
                {
                    Some(choice.clone())
                }
                _ => None,
            };
            let Some(choice) = take else {
                if self.doc_told.get(&folder).is_none_or(|t| h - *t >= DAY) {
                    self.doc_told.insert(folder, h);
                    let mut row =
                        owners::record("doctrines", h, &sv, "hoi4_doctrine_adopt", json!({}));
                    if matches!(sv.verdict, owners::Verdict::Take { .. }) {
                        // valued and paid for, but another experience order is out
                        row["kind"] = json!("hold");
                        row["why"] = json!(format!(
                            "{}; waits for the verdict of the order out (one adoption at a time)",
                            row["why"].as_str().unwrap_or("")
                        ));
                    }
                    d.records.push(row);
                }
                continue;
            };
            let c = crate::exec_pool::Choice {
                id: choice.id.clone(),
                cause: choice.cause.clone(),
                data: choice.data.clone(),
            };
            let mut o = crate::exec_pool::Pool::order(&owner, &c, &pic);
            let mut order = Order::new(
                "officer_corps",
                o.id.clone(),
                "hoi4_doctrine_adopt",
                std::mem::take(&mut o.args),
            );
            order.objects = o.objects;
            order.cause = o.cause;
            order.value = match &sv.verdict {
                owners::Verdict::Take { value, .. } => *value,
                _ => 0.0,
            };
            order.facts = vec!["alerts".into()];
            order.max_age = DAY;
            self.doc_sent.insert(
                order.id.clone(),
                (c.id.clone(), owners::Doctrines::dependency(&c)),
            );
            self.waiting.insert(DOCTRINE_WAIT.to_string(), h);
            self.doc_told.insert(folder, h);
            d.records.push(owners::record(
                "doctrines",
                h,
                &sv,
                "hoi4_doctrine_adopt",
                json!({"cause": c.cause}),
            ));
            d.orders.push(order);
            sent = true;
        }
    }
}

/// The units lane's row of the operations running (each with its armies).
const OPERATION_ROW: &str = "units:operation";
/// The supply lane's day row per army of a running operation (supply, cause, action, effect, helps).
pub const SUPPLY_ARMIES_ROW: &str = "supply:armies";
/// The supply each candidate axis of a running operation reaches (exec_units/theatre.rs axis_supply).
pub const SUPPLY_AXES_ROW: &str = "supply:axes";

/// One army's open supply recovery.
#[derive(Clone, Debug)]
struct Recovery {
    op: String,
    opened: GameHour,
    supply_at_open: Option<f64>,
    /// levers pulled (kind, hour)
    steps: Vec<(String, GameHour)>,
    /// a motorisation order out: (order id, hour, level ordered, supply received at the starving provinces then)
    motor: Option<(String, GameHour, u64, f64)>,
    /// a raise moved nothing or was refused: the other levers stand alone
    motor_spent: bool,
    /// a railway out: (order id, hour, province, supply received then, railway level there then)
    rail: Option<(String, GameHour, u32, f64, Option<f64>)>,
    /// provinces a railway was sent to in this recovery (never sent twice)
    rail_tried: BTreeSet<u32>,
    /// the last measured effect (the day row carries it)
    measured: Option<Value>,
}

/// THE SUPPLY RECOVERY (decision contract: a recovery acts and closes by its effect). Once a game
/// day while an operation runs it reads the one supply picture (the full hoi4_supply read the
/// factories share) and, for each army of a running operation whose attacking divisions stand
/// below the game's LOW_SUPPLY, opens a recovery that pulls the levers in order
/// ([`crate::exec_units::theatre::recovery_levers`]): its hubs' motorisation one level where free
/// trucks cover it (the game's own player action, judged by the supply the starving provinces
/// receive a day later), else the trucks it waits for as the shortfall the factories answer; the
/// axis thinned to what its supply carries and the main effort to the operation's army whose
/// supply carries spare divisions (both the allocation's, named with the bound). It closes only
/// when the attacking divisions' supply is back at or above LOW_SUPPLY (or the operation ended,
/// closed as not restored), never by a quiet day. Every row carries its inputs.
#[derive(Default)]
pub struct SupplyLane {
    last: Option<GameHour>,
    open: std::collections::BTreeMap<String, Recovery>,
}

impl SupplyLane {
    fn ops(mem: &dyn Memory, hour: GameHour) -> Vec<(String, Vec<String>)> {
        let Some(row) = mem
            .get(OPERATION_ROW)
            .filter(|r| r["hour"].as_i64().is_none_or(|h| hour - h <= DAY))
        else {
            return Vec::new();
        };
        row["ops"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let armies: Vec<String> = o["armies"]
                    .as_array()?
                    .iter()
                    .filter_map(|a| a.as_str().map(str::to_string))
                    .collect();
                Some((o["op"].as_str()?.to_string(), armies))
            })
            .collect()
    }
    /// op -> (its deadline hour, the own states it attacks from)
    /// army -> the closing arm's `arm_supply_need` row the units lane published this game day in
    /// its operation row (ops.rs mobile_aim: no target's stretch carries the arm's attack).
    fn arm_needs(mem: &dyn Memory, hour: GameHour) -> BTreeMap<String, Value> {
        let Some(row) = mem
            .get(OPERATION_ROW)
            .filter(|r| r["hour"].as_i64().is_none_or(|h| hour - h <= DAY))
        else {
            return BTreeMap::new();
        };
        row["arm_needs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| Some((n["army"].as_str()?.to_string(), n.clone())))
            .collect()
    }
    fn op_meta(mem: &dyn Memory) -> BTreeMap<String, (Option<i64>, BTreeSet<u32>)> {
        let Some(row) = mem.get(OPERATION_ROW) else {
            return BTreeMap::new();
        };
        row["ops"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let border = o["border"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_u64().and_then(|x| u32::try_from(x).ok()))
                    .collect();
                Some((
                    o["op"].as_str()?.to_string(),
                    (o["deadline"].as_i64(), border),
                ))
            })
            .collect()
    }
    fn running(&self, pic: &Picture, mem: &dyn Memory) -> bool {
        (!Self::ops(mem, pic.hour).is_empty() || !self.open.is_empty())
            && self.last.is_none_or(|at| pic.hour - at >= DAY)
    }
    fn level(pic: &Picture, army: &str) -> Option<u64> {
        pic.get("armies")?["armies"]
            .as_array()?
            .iter()
            .find(|a| a["army"] == json!(army))?["motorization"]
            .as_u64()
    }
    fn truck_stock(pic: &Picture) -> Option<f64> {
        pic.get("stockpile")?["equipment"]
            .as_array()?
            .iter()
            .find(|r| r["archetype"] == json!(TRUCKS))?["stockpile"]
            .as_f64()
    }
}

impl Lane for SupplyLane {
    fn name(&self) -> &'static str {
        "supply"
    }
    fn sections(&self) -> &[&'static str] {
        &["armies", "stockpile"]
    }
    fn due(&self, pic: &Picture, mem: &dyn Memory) -> bool {
        self.running(pic, mem)
    }
    fn extra_reads(&self, pic: &Picture, mem: &dyn Memory) -> Vec<(String, Value)> {
        if self.running(pic, mem) {
            vec![(SUPPLY_READ.to_string(), supply_read_args())]
        } else {
            Vec::new()
        }
    }
    fn decide(
        &mut self,
        pic: &Picture,
        mem: &dyn Memory,
        _plan: &Value,
        outcomes: &[Outcome],
        _broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = Decision::default();
        let hour = pic.hour;
        // a motorisation the game refused spends that lever
        for o in outcomes {
            for (army, r) in self.open.iter_mut() {
                if r.motor.as_ref().is_some_and(|m| m.0 == o.id) {
                    if let Result_::Refused(why) | Result_::Diverged(why) = &o.result {
                        d.records.push(json!({"kind": "supply_recovery_effect", "by": "supply", "army": army, "op": r.op, "lever": "motorize",
                            "effect": "refused", "why": why}));
                        r.motor = None;
                        r.motor_spent = true;
                    }
                }
                if r.rail.as_ref().is_some_and(|m| m.0 == o.id) {
                    if let Result_::Refused(why) | Result_::Diverged(why) = &o.result {
                        let row = json!({"kind": "supply_recovery_effect", "by": "supply", "army": army, "op": r.op, "lever": "rail", "effect": "refused", "why": why});
                        d.records.push(row.clone());
                        r.measured = Some(row);
                        r.rail = None;
                    }
                }
            }
        }
        if !self.running(pic, mem) {
            return d;
        }
        self.last = Some(hour);
        let Some(sp) = pic
            .extra(SUPPLY_READ, &supply_read_args())
            .and_then(SupplyPicture::of)
        else {
            if !self.open.is_empty() {
                d.records.push(json!({"kind": "supply_recovery_hold", "by": "supply", "armies": self.open.keys().collect::<Vec<_>>(),
                    "unknown": ["supply: the full hoi4_supply read is absent or carries no figures"], "why": "nothing is pulled or closed on an unread supply"}));
            }
            return d;
        };
        let (low, low_note) = sp.low_line();
        let ops = Self::ops(mem, hour);
        let stock = Self::truck_stock(pic);
        let truck_lack = OpsShortfall::of(&sp)
            .equipment
            .get(TRUCKS)
            .map_or(0.0, |e| e.0);
        // an operation that ended closes its recoveries as they stand (never as restored)
        let running: HashSet<&String> = ops.iter().flat_map(|(_, a)| a.iter()).collect();
        let ended: Vec<String> = self
            .open
            .keys()
            .filter(|a| !running.contains(a))
            .cloned()
            .collect();
        for army in ended {
            let Some(r) = self.open.remove(&army) else {
                continue;
            };
            let now = sp.army(&army);
            d.records.push(json!({"kind": "supply_recovery_closed", "by": "supply", "army": army, "op": r.op, "outcome": "not_restored",
                "why": "the operation ended", "inputs": {"army": now.row(), "low_supply": low, "low_note": low_note},
                "opened": r.opened, "supply_at_open": r.supply_at_open, "steps": r.steps.iter().map(|s| json!([s.0, s.1])).collect::<Vec<_>>()}));
        }
        let meta = Self::op_meta(mem);
        let needs = Self::arm_needs(mem, hour);
        let mut armies_out = serde_json::Map::new();
        let mut axes_out = Vec::new();
        for (op, armies) in &ops {
            let (deadline, border) = meta.get(op).cloned().unwrap_or_default();
            let days_left = deadline.map(|t| ((t - hour) as f64 / DAY as f64).max(0.0));
            axes_out.extend(axis_supply(&sp, op, &border));
            // THE CLOSING ARM'S NEED IS A STARVING-ARMY INPUT (the arm attacks a target no stretch's
            // supply carries and says so): its army is read even when the operation row lists it
            // under no axis, and the own provinces facing its targets join its starving ones
            let op_needs: Vec<(&String, &Value)> = needs
                .iter()
                .filter(|(_, n)| n["operation"] == json!(op))
                .collect();
            let mut names: Vec<&String> = armies.iter().collect();
            names.extend(op_needs.iter().map(|x| x.0).filter(|a| !armies.contains(a)));
            let mut reads: Vec<_> = names.iter().map(|a| sp.army(a)).collect();
            for a in reads.iter_mut() {
                // a need read short (every target's stretch read below the line) is a fact; an
                // unread one ("unknown") is named in the row and counts for no action
                if let Some((_, n)) = op_needs
                    .iter()
                    .find(|x| *x.0 == a.army)
                    .filter(|x| x.1["choice"] == "short")
                {
                    let facing = n["own_provinces"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|q| q.as_u64().and_then(|x| u32::try_from(x).ok()));
                    a.starving_provinces
                        .extend(facing.filter(|q| sp.provinces.contains_key(q)));
                }
            }
            for a in &reads {
                let need = op_needs
                    .iter()
                    .find(|x| *x.0 == a.army)
                    .map(|x| x.1.clone());
                let by_need = need.as_ref().is_some_and(|n| n["choice"] == "short");
                let Some(supply) = a.supply else {
                    armies_out.insert(a.army.clone(), json!({"op": op, "supply": "UNKNOWN:supply", "starving": "UNKNOWN", "helps": false}));
                    continue;
                };
                let level = Self::level(pic, &a.army);
                let cause = supply_cause(&sp, a);
                let inputs = json!({"army": a.row(), "low_supply": low, "low_note": low_note, "level": level.map_or(json!("UNKNOWN:motorization"), |l| json!(l)),
                    "truck_stock": stock.map_or(json!("UNKNOWN:truck_stock"), |s| json!(s)), "trucks_fielded_lack": truck_lack,
                    "hub_truck_cost": sp.hub_truck_cost.map_or(json!("UNKNOWN:hub_truck_cost"), |c| json!(c)),
                    "motor_bonus": sp.motor_bonus.map_or(json!("UNKNOWN:motor_bonus"), |c| json!(c)), "cause": cause.row(),
                    "days_left": days_left.map_or(json!("UNKNOWN:operation_deadline"), |x| json!(x)),
                    "arm_need": need.clone().unwrap_or(Value::Null), "starving_by_arm_need": by_need});
                if supply >= low && !by_need {
                    if let Some(r) = self.open.remove(&a.army) {
                        d.records.push(json!({"kind": "supply_recovery_closed", "by": "supply", "army": a.army, "op": op, "outcome": "restored",
                            "why": format!("{} at {supply:.2}, at or above the game's low-supply line {low:.2}", a.of), "inputs": inputs,
                            "opened": r.opened, "days": (hour - r.opened) as f64 / DAY as f64, "supply_at_open": r.supply_at_open,
                            "steps": r.steps.iter().map(|s| json!([s.0, s.1])).collect::<Vec<_>>()}));
                    }
                    let day = json!({"op": op, "supply": supply, "of": a.of, "starving": false, "cause": "none", "helps": true});
                    d.records.push(json!({"kind": "supply_army_day", "by": "supply", "army": a.army, "row": day}));
                    armies_out.insert(a.army.clone(), day);
                    continue;
                }
                let r = self.open.entry(a.army.clone()).or_insert_with(|| {
                    d.records.push(json!({"kind": "supply_recovery_open", "by": "supply", "army": a.army, "op": op, "inputs": inputs.clone(),
                        "why": if supply < low { format!("{} at {supply:.2}, below the game's low-supply line {low:.2}", a.of) }
                            else { format!("the closing arm's need: no stretch facing its targets carries its attack ({} at {supply:.2})", a.of) }}));
                    Recovery { op: op.clone(), opened: hour, supply_at_open: Some(supply), steps: Vec::new(), motor: None, motor_spent: false, rail: None,
                        rail_tried: BTreeSet::new(), measured: None }
                });
                // the raise judged by its effect a day later: the supply the starving provinces receive
                if let Some((id, at, to, before)) = r.motor.clone() {
                    let reached = level.is_some_and(|l| l >= to);
                    let moved = a.received > before;
                    let row = json!({"kind": "supply_recovery_effect", "by": "supply", "army": a.army, "op": op, "lever": "motorize", "order": id,
                        "effect": match (reached, moved) { (false, _) => "not_applied", (true, true) => "supply_moved", (true, false) => "no_supply_moved" },
                        "received_before": before, "received_now": a.received, "level_ordered": to, "hours": hour - at, "inputs": inputs.clone()});
                    d.records.push(row.clone());
                    r.measured = Some(row);
                    r.motor = None;
                    r.motor_spent = !(reached && moved);
                }
                // a railway judged on every read until its level rises or the supply moves
                if let Some((id, at, q, before, rail_before)) = r.rail.clone() {
                    let rail_now =
                        sp.railway.get(&q).copied().or_else(|| {
                            sp.nodes.values().find(|n| n.0 == Some(q)).and_then(|n| n.1)
                        });
                    let raised = match (rail_before, rail_now) {
                        (Some(b), Some(n)) => n > b,
                        (None, Some(n)) => n > 0.0,
                        _ => false,
                    };
                    let effect = match (raised, a.received > before) {
                        (_, true) => "supply_moved",
                        (true, false) => "rail_raised_no_supply_moved",
                        (false, false) => "pending",
                    };
                    let row = json!({"kind": "supply_recovery_effect", "by": "supply", "army": a.army, "op": op, "lever": "rail", "order": id, "effect": effect,
                        "province": q, "rail_before": rail_before, "rail_now": rail_now, "received_before": before, "received_now": a.received,
                        "hours": hour - at, "inputs": inputs.clone()});
                    d.records.push(row.clone());
                    r.measured = Some(row);
                    if effect != "pending" {
                        r.rail = None;
                    }
                }
                let (levers, mut unknown) =
                    recovery_levers(&sp, a, level, stock, truck_lack, r.motor_spent, &reads);
                let (ranked, more) =
                    rank_supply_actions(&sp, a, &cause, &levers, &r.rail_tried, days_left);
                unknown.extend(more);
                unknown.extend(cause.unknown.iter().cloned());
                let ranked_rows: Vec<Value> = ranked.iter().map(|x| x.row()).collect();
                let best = ranked.iter().find(|x| x.orderable).cloned();
                let mut ordered: Option<String> = None;
                for lv in &levers {
                    r.steps.push((lv.kind().to_string(), hour));
                    let mut row = json!({"kind": "supply_recovery_step", "by": "supply", "army": a.army, "op": op, "chose": lv.row(),
                        "inputs": inputs.clone(), "ranked": ranked_rows, "unknown": unknown});
                    if let crate::exec_units::theatre::Lever::Motorize { to, trucks, .. } = lv {
                        let id = format!("supply:motor:{}:{to}", a.army);
                        let mut o = Order::new(
                            "supply",
                            id.clone(),
                            "hoi4_army_motorization",
                            json!({"army": a.army, "level": to}),
                        );
                        o.objects = vec![format!("motorization:{}", a.army)];
                        o.cause = format!("supply:{}:{to}:{:.3}", a.army, a.received);
                        // its worth: the supply the attacking divisions miss under the game's line
                        o.value = (low - supply) * a.divisions as f64;
                        o.facts = vec!["armies".into(), "stockpile".into()];
                        row["order"] = json!(id);
                        row["trucks"] = json!(trucks);
                        r.motor = Some((id.clone(), hour, *to, a.received));
                        ordered = Some(id);
                        d.orders.push(o);
                    }
                    d.records.push(row);
                }
                // nothing faster acts: the railway the cause asks (sent once per province a recovery)
                if let Some(b) = best
                    .as_ref()
                    .filter(|b| b.action == "rail" && ordered.is_none())
                {
                    if let Some(q) = b.province {
                        let id = format!("supply:rail:{}:{q}", a.army);
                        let mut o = Order::new(
                            "supply",
                            id.clone(),
                            "hoi4_railway_build",
                            json!({"to_province": q, "from_nearest_node": true}),
                        );
                        o.objects = vec![format!("railway:{q}")];
                        o.cause = format!("supply:{}:rail:{q}:{:.3}", a.army, a.received);
                        o.value = (low - supply) * a.divisions as f64;
                        o.facts = vec!["armies".into()];
                        let rail_before = sp.railway.get(&q).copied().or_else(|| {
                            sp.nodes.values().find(|n| n.0 == Some(q)).and_then(|n| n.1)
                        });
                        r.rail = Some((id.clone(), hour, q, a.received, rail_before));
                        r.rail_tried.insert(q);
                        r.steps.push(("rail".into(), hour));
                        d.records.push(json!({"kind": "supply_recovery_step", "by": "supply", "army": a.army, "op": op, "chose": b.row(), "order": id,
                            "inputs": inputs.clone(), "ranked": ranked_rows, "unknown": unknown}));
                        ordered = Some(id);
                        d.orders.push(o);
                    }
                }
                let chosen = best.as_ref().filter(|_| ordered.is_some());
                let helps = chosen.is_some_and(|b| b.helps_within(days_left));
                if !helps {
                    d.records.push(json!({"kind": "supply_recovery_no_help", "by": "supply", "army": a.army, "op": op, "inputs": inputs.clone(),
                        "ranked": ranked_rows, "unknown": unknown, "ordered": ordered,
                        "why": "no action read to act inside the operation's remaining days: the operation changes axis (supply:axes) instead of waiting"}));
                }
                if levers.is_empty() && ordered.is_none() {
                    d.records.push(json!({"kind": "supply_recovery_hold", "by": "supply", "army": a.army, "op": op, "inputs": inputs.clone(), "unknown": unknown,
                        "why": "no lever applies today: the recovery stays open until the attacking divisions are back at the game's low-supply line"}));
                }
                let day = json!({"op": op, "supply": supply, "of": a.of, "starving": true, "by_arm_need": by_need, "cause": cause.cause, "deficit": cause.deficit,
                    "action": chosen.map(|b| b.action), "order": ordered, "expected": chosen.and_then(|b| b.gain), "days_to_effect": chosen.and_then(|b| b.days),
                    "measured": r.measured.as_ref().map(|m| json!({"lever": m["lever"], "effect": m["effect"], "received_now": m["received_now"]})),
                    "helps": helps, "days_left": days_left});
                d.records.push(json!({"kind": "supply_army_day", "by": "supply", "army": a.army, "row": day, "inputs": inputs}));
                armies_out.insert(a.army.clone(), day);
            }
        }
        // the shared assessment the operations read: each army's supply, cause and whether an
        // action acts inside the operation; the supply each candidate axis reaches
        d.writes.push(MemoryWrite {
            key: SUPPLY_ARMIES_ROW.into(),
            value: json!({"hour": hour, "armies": armies_out}),
        });
        d.writes.push(MemoryWrite {
            key: SUPPLY_AXES_ROW.into(),
            value: json!({"hour": hour, "axes": axes_out}),
        });
        d
    }
}

#[cfg(test)]
#[path = "exec_owner_lanes_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "exec_factories_tests.rs"]
mod factories_tests;
