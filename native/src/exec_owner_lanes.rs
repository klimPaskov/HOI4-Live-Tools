//! The pool owners as lanes of the executor core (exec_loop): each decides every game hour from
//! the picture, with no tool call of its own; its orders go out in the core's batch. A pool with
//! a core lane has one writer: while `plan.executor.core` is true the old tick lane of that pool
//! stays off (`owned_by_core`).
//!
//! A lane whose facts have no picture section yet declares the read as an extra read at most
//! once a game day, or at once on its signal (an empty slot, a changed section), and keeps the
//! body until the next one.
use crate::exec_core::{Decision, Expect, ExpectTest, Lane, Memory, Order, Outcome, Picture, Result_};
use crate::owners;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

type GameHour = i64;
const DAY: GameHour = 24;

/// The pools the core owns while `plan.executor.core` is true (the old tick lanes of these names
/// stay off: one writer per pool). Military factories stay with the tick: its production
/// family (the factories, production, balance and stockpile lanes) also opens lines, answers
/// shortages and keeps the train line, which the core lane does not yet; owning the pool there
/// made two writers.
pub const CORE_POOLS: [&str; 2] = ["research", "construction"];

/// Every pool with a core lane, owned or not (the writers row names each one's writer).
pub const POOLS: [&str; 3] = ["research", "construction", "factories"];

/// Whether the old tick lane `name` is off because a core lane owns its pool. Construction is
/// owned while the plan has no construction rows and no build order (the core lane builds what
/// the targets call for; the rows stay with the tick lane until the core lane reads them).
pub fn owned_by_core(plan: &Value, name: &str) -> bool {
    plan["executor"]["core"] == json!(true)
        && CORE_POOLS.contains(&name)
        && (name != "construction" || !has_construction_rows(plan))
        && (name != "factories" || !has_production_rows(plan))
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
        let in_tick = tick_lanes.contains(&pool);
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
                faults.push(json!({"kind": "fault", "by": format!("pool:{pool}"), "chose": {"id": pool},
                    "why": if core {
                        "no writer: the core owns the pool and no core lane of it is registered"
                    } else {
                        "no writer: the core does not own the pool and no tick lane of it runs"
                    }}));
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
/// (repeated daily while it stands), so an owner that decides nothing is never silent.
#[derive(Default)]
struct IdleWatch {
    since: Option<GameHour>,
    told: Option<GameHour>,
}

impl IdleWatch {
    fn see(&mut self, pic: &Picture, alert: &str, pool: &str, owns: bool) -> Option<Value> {
        if !owns || !alert_up(pic, alert) {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(pic.hour);
        if pic.hour - since >= DAY && self.told.is_none_or(|t| pic.hour - t >= DAY) {
            self.told = Some(pic.hour);
            return Some(json!({"kind": "fault", "by": format!("pool:{pool}"), "chose": {"id": alert},
                "why": format!("the game's {alert} alert has stood {} game hours while the core lane writes the pool", pic.hour - since)}));
        }
        None
    }
}

fn has_production_rows(plan: &Value) -> bool {
    plan["production"].as_array().is_some_and(|a| !a.is_empty())
        || plan["production_priority"].as_array().is_some_and(|a| !a.is_empty())
}

fn has_construction_rows(plan: &Value) -> bool {
    plan["construction"].as_array().is_some_and(|a| !a.is_empty())
        || plan["construction_plan"].as_array().is_some_and(|a| !a.is_empty())
}

/// The core lanes of the pool owners, in the order of their measured idle days.
pub fn lanes() -> Vec<Box<dyn Lane>> {
    vec![
        Box::new(ResearchLane::default()),
        Box::new(ConstructionLane::default()),
        Box::new(FactoriesLane::default()),
    ]
}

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
    /// tech -> researched signature it was refused at
    held: HashMap<String, u64>,
    /// order id -> tech, for the outcomes
    sent: HashMap<String, String>,
    /// the plan's research.tech goals at the last decision (asked of the read as `toward`)
    goals: Vec<String>,
    /// slot -> hour of an order not yet judged (the slot is not ordered again meanwhile)
    waiting: HashMap<i64, GameHour>,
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
        _mem: &dyn Memory,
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
        d.records.extend(self.watch.see(pic, SLOT_ALERT, "research", true));
        let Some(body) = self.slots_now(pic) else {
            return d;
        };
        let body = &body;
        let sig = Self::signature(body);
        for o in outcomes {
            let slot = o.id.split(':').nth(1).and_then(|n| n.parse::<i64>().ok());
            let not_taken = match &o.result {
                Result_::Refused(why) | Result_::Diverged(why) => Some(why.clone()),
                Result_::Applied => None,
                Result_::Pending => continue,
                Result_::Deferred(_) => None,
            };
            if let Some(slot) = slot {
                self.waiting.remove(&slot);
            }
            if let (Some(why), Some(tech)) = (not_taken, self.sent.get(&o.id)) {
                self.held.insert(tech.clone(), sig);
                d.records.push(json!({"kind": "hold", "by": "pool:research",
                    "chose": {"id": tech}, "why": format!("the game did not take it ({why}): held until the researched set changes")}));
            }
        }
        // an order unjudged for a day no longer reserves its slot
        self.waiting.retain(|_, at| pic.hour - *at < DAY);
        self.held.retain(|_, at| *at == sig);
        // the offer: this hour's read (with the plan's goals when the read carries them), else
        // the one kept
        self.goals = owners::tech_goals(plan);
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
            let due = match step["not_before"].as_str().and_then(crate::plan_predicate::date_hour) {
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
            .filter(|t| !busy.contains(t.as_str()) && !self.held.contains_key(t))
            .collect();
        let in_time = |t: &str, ahead: i64| {
            offer["start_years"][t]
                .as_i64()
                .is_none_or(|y| y <= year + ahead)
        };
        let mut ranked: Vec<(u8, f64, String, String)> = Vec::new();
        for ahead in [0, 1] {
            for t in open.iter().filter(|t| in_time(t, ahead)) {
                let (rank, value, why) = match rows.iter().position(|r| r == t) {
                    Some(i) => (3, -(i as f64), "the plan's research row".to_string()),
                    None => match owners::tech_value(t, offer, plan, pic.hour) {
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
                .then(offer["start_years"][&a.2].as_i64().cmp(&offer["start_years"][&b.2].as_i64()))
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
            d.records.push(json!({"kind": "choose", "by": "pool:research",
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
/// idle / 15 + 1 lines. A (building, state) the game refused is held until the queue changes.
/// The room comes from the state table (a pure memory read: hoi4_state_slots takes the input
/// lease and is no read for the core). A lane that owns idle factories and places nothing says
/// why in a row once a game day.
#[derive(Default)]
pub struct ConstructionLane {
    /// hoi4_economy: (hour, body)
    economy: Option<(GameHour, Value)>,
    /// own states with room (hour, hoi4_states table rows)
    states: Option<(GameHour, Value)>,
    /// "building:state" -> queue signature it was refused at
    held: HashMap<String, u64>,
    /// order id -> "building:state"
    sent: HashMap<String, String>,
    /// the queue signature an order went out at (no second order until the queue moves or a day)
    waiting: Option<(GameHour, u64)>,
    /// the hour the last "places nothing" row was written
    told: Option<GameHour>,
    gate: Gate,
    watch: IdleWatch,
}

const CIV_ALERT: &str = "free_civilian_factories";
const MIL_ALERT: &str = "free_military_factories";

const ECONOMY: &str = "hoi4_economy";
const STATES: &str = "hoi4_states";

/// The state table's own states with a free shared slot.
fn room_args() -> Value {
    json!({"owned_only": true, "min_free_slots": 1, "limit": 128})
}

impl ConstructionLane {
    fn queue_sig(pic: &Picture) -> u64 {
        pic.sections.get("construction").map_or(0, |s| s.counter)
    }
    fn idle(&self) -> i64 {
        self.economy.as_ref().map_or(0, |(_, e)| {
            e["civilian_factories_idle"]
                .as_i64()
                .or(e["civilian_factories_available_for_projects"].as_i64())
                .unwrap_or(0)
        })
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
                    .flat_map(|b| b["own_border_states"].as_array().cloned().unwrap_or_default())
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
        rows.into_iter().map(|(e, _, id, free)| (id, e, free)).collect()
    }
    /// The daily row of an owner that places nothing.
    fn quiet(&mut self, d: &mut Decision, hour: GameHour, why: String) {
        if self.told.is_none_or(|t| hour - t >= DAY) {
            self.told = Some(hour);
            d.records.push(json!({"kind": "hold", "by": "pool:construction",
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
                    || self.economy.as_ref().is_some_and(|(at, _)| pic.hour - *at >= DAY)))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        if !self.gate.owns() {
            return out;
        }
        // both reads once a game day, and again when the queue moved
        let stale = |r: &Option<(GameHour, Value)>| {
            r.as_ref()
                .is_none_or(|(at, _)| pic.hour - *at >= DAY || (pic.changed.contains("construction") && *at < pic.hour))
        };
        if stale(&self.economy) {
            out.push((ECONOMY.to_string(), json!({})));
        }
        if (self.idle() > 0 || alert_up(pic, CIV_ALERT) || self.economy.is_none()) && stale(&self.states) {
            out.push((STATES.to_string(), room_args()));
        }
        out
    }
    fn decide(
        &mut self,
        pic: &Picture,
        _mem: &dyn Memory,
        plan: &Value,
        outcomes: &[Outcome],
        _broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = Decision::default();
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "construction", pic.hour) {
            return d;
        }
        d.records.extend(self.watch.see(pic, CIV_ALERT, "construction", true));
        let sig = Self::queue_sig(pic);
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((pic.hour, e.clone()));
        }
        if let Some(st) = pic.extra(STATES, &room_args()) {
            self.states = Some((pic.hour, st.clone()));
        }
        for o in outcomes {
            if let (Result_::Refused(why) | Result_::Diverged(why), Some(key)) = (&o.result, self.sent.get(&o.id)) {
                self.held.insert(key.clone(), sig);
                d.records.push(json!({"kind": "hold", "by": "pool:construction", "chose": {"id": key},
                    "why": format!("the game did not take it ({why}): held until the queue changes")}));
            }
            if !matches!(o.result, Result_::Pending) {
                self.waiting = None;
            }
        }
        self.held.retain(|_, at| *at == sig);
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
            self.quiet(&mut d, pic.hour, "no economy read yet (hoi4_economy did not answer)".into());
            return d;
        }
        let idle = self.idle();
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
        let (jobs, why) = owners::construction_default(plan, pic.hour, at_war);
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
        'jobs: for job in jobs.iter().cycle().take(jobs.len() * lines) {
            if placed >= lines {
                break;
            }
            let building = job["building"].as_str().unwrap_or("");
            for (id, exposed, free) in &order {
                let key = format!("{building}:{id}");
                // one order per state an hour (its count carries the rest)
                if self.held.contains_key(&key) || used.contains(id) {
                    continue;
                }
                let count = (*free).min(job["count"].as_i64().unwrap_or(2).max(lines as i64)).max(1);
                used.insert(*id);
                let oid = format!("construction:{id}:{building}");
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
                    "why": format!("{why}; {idle} civilian factories idle; state {id}: {}, infrastructure rank {}, {free} free slots",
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
            self.quiet(&mut d, pic.hour, format!("{idle} civilian factories idle and no own state with room the game has not refused ({} states with room read)", states.len()));
        }
        d
    }
}


// ---------------------------------------------------------------------------------------------
// Military factories

/// Idle military factories (the economy's military factories less every military line's
/// requested ones) go to the existing military lines, the line whose equipment the fielded
/// divisions lack most first (the stockpile's fielded_short per archetype), then the line that
/// runs at the highest efficiency (no valuation beyond that: the line the factories lose least
/// on). A line the game refused is held until the production section changes.
#[derive(Default)]
pub struct FactoriesLane {
    economy: Option<(GameHour, Value)>,
    held: HashMap<i64, u64>,
    sent: HashMap<String, i64>,
    waiting: Option<(GameHour, u64)>,
    gate: Gate,
    watch: IdleWatch,
}

impl FactoriesLane {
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
                    l["factory_counters"]["requested_factories_raw_signed"].as_i64().unwrap_or(0),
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
                    || self.economy.as_ref().is_none_or(|(at, _)| pic.hour - *at >= DAY)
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
            vec![(ECONOMY.to_string(), json!({}))]
        } else {
            Vec::new()
        }
    }
    fn decide(
        &mut self,
        pic: &Picture,
        _mem: &dyn Memory,
        plan: &Value,
        outcomes: &[Outcome],
        _broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = Decision::default();
        // one writer per pool: the tick lane writes it while the core does not own it
        if !self.gate.set(plan, "factories", pic.hour) {
            return d;
        }
        d.records.extend(self.watch.see(pic, MIL_ALERT, "factories", true));
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((pic.hour, e.clone()));
        }
        let sig = pic.sections.get("production").map_or(0, |s| s.counter);
        for o in outcomes {
            if let (Result_::Refused(why) | Result_::Diverged(why), Some(line)) = (&o.result, self.sent.get(&o.id)) {
                self.held.insert(*line, sig);
                d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": format!("line:{line}")},
                    "why": format!("the game did not take it ({why}): held until the lines change")}));
            }
            if !matches!(o.result, Result_::Pending) {
                self.waiting = None;
            }
        }
        self.held.retain(|_, at| *at == sig);
        if self.waiting.is_some_and(|(at, was)| was == sig && pic.hour - at < DAY)
        {
            return d;
        }
        let idle = self.idle(pic);
        if idle <= 0 || self.economy.is_none() {
            return d;
        }
        let short: HashMap<String, f64> = pic
            .get("stockpile")
            .and_then(|s| s["equipment"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|r| {
                let v = r["fielded_short"].as_f64()?;
                (v > 0.0).then(|| (r["archetype"].as_str().unwrap_or("").to_string(), v))
            })
            .collect();
        let short_of = |eq: &str| {
            short
                .iter()
                .filter(|(a, _)| !a.is_empty() && eq.starts_with(a.as_str()))
                .map(|(_, v)| *v)
                .fold(0.0, f64::max)
        };
        let mut lines: Vec<(i64, String, i64, f64)> = Self::lines(pic)
            .into_iter()
            .filter(|l| !self.held.contains_key(&l.0))
            .collect();
        lines.sort_by(|a, b| {
            short_of(&b.1)
                .total_cmp(&short_of(&a.1))
                .then(b.3.total_cmp(&a.3))
                .then(a.0.cmp(&b.0))
        });
        let Some(best) = lines.first().cloned() else {
            d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": "military_factories"},
                "why": format!("{idle} military factories idle and no military line the game has not refused (a new line needs a production row or the designer)")}));
            return d;
        };
        let lack = short_of(&best.1);
        let id = format!("factories:{}:{}", best.0, best.2 + idle);
        let mut o = Order::new(
            "factories",
            id.clone(),
            "hoi4_production_set",
            json!({"line": best.0, "equipment": best.1, "factories": best.2 + idle}),
        );
        o.objects = vec![format!("line:{}", best.0)];
        o.cause = format!("{sig}:{}", best.0);
        o.facts = vec!["production".into()];
        o.max_age = DAY;
        self.sent.insert(id, best.0);
        self.waiting = Some((pic.hour, sig));
        let rejected: Vec<Value> = lines
            .iter()
            .skip(1)
            .take(3)
            .map(|l| json!({"id": format!("line:{}", l.0), "value": short_of(&l.1), "why": "lacked less, or a lower efficiency"}))
            .collect();
        d.records.push(json!({"kind": "choose", "by": "pool:factories",
            "chose": {"id": format!("line:{}", best.0), "objects": [format!("line:{}", best.0)],
                      "order": "hoi4_production_set", "value": lack},
            "why": if lack > 0.0 {
                format!("{idle} idle military factories to {}: the fielded divisions lack {lack:.0} of it", best.1)
            } else {
                format!("{idle} idle military factories to {} (no shortage read: the line at the highest efficiency, {:.0}%)", best.1, best.3)
            },
            "rejected": rejected}));
        d.orders.push(o);
        d
    }
}

#[cfg(test)]
#[path = "exec_owner_lanes_tests.rs"]
mod tests;
