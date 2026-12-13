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
/// stay off: one writer per pool).
pub const CORE_POOLS: [&str; 3] = ["research", "construction", "factories"];

/// Whether the old tick lane `name` is off because a core lane owns its pool. Construction is
/// owned while the plan has no construction rows and no build order (the core lane builds what
/// the targets call for; the rows stay with the tick lane until the core lane reads them).
pub fn owned_by_core(plan: &Value, name: &str) -> bool {
    plan["executor"]["core"] == json!(true)
        && CORE_POOLS.contains(&name)
        && (name != "construction" || !has_construction_rows(plan))
        && (name != "factories" || !has_production_rows(plan))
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
/// research target); the plan's `research` rows rank first. A technology the game did not take is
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
}

const TECH_READ: &str = "hoi4_technology_list";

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
        &["research"]
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let Some(body) = pic.get("research") else {
            return Vec::new();
        };
        if Self::empty_slots(body).is_empty() {
            return Vec::new();
        }
        // read when nothing is held, a day after the last read, or once the researched set moved
        let sig = Self::signature(body);
        let stale = self
            .offer
            .as_ref()
            .is_none_or(|(at, was, _)| *was != sig || pic.hour - *at >= DAY);
        if stale {
            vec![(TECH_READ.to_string(), Self::args(&self.goals))]
        } else {
            Vec::new()
        }
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        pic.get("research")
            .is_some_and(|b| !Self::empty_slots(b).is_empty())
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
        let Some(body) = pic.get("research") else {
            return d;
        };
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
            o.expect = Some(Expect {
                section: "research".into(),
                path: format!("/slots/{slot}/researching"),
                test: ExpectTest::Equals(json!(pick.2)),
            });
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
#[derive(Default)]
pub struct ConstructionLane {
    /// hoi4_economy: (hour, body)
    economy: Option<(GameHour, Value)>,
    /// own states (hour, rows of hoi4_states)
    states: Option<(GameHour, Value)>,
    /// free shared slots per state (hour, state -> free)
    slots: Option<(GameHour, HashMap<i64, i64>)>,
    /// "building:state" -> queue signature it was refused at
    held: HashMap<String, u64>,
    /// order id -> "building:state"
    sent: HashMap<String, String>,
    /// the last state ids asked of the slot read
    asked: Vec<i64>,
    /// the queue signature an order went out at (no second order until the queue moves or a day)
    waiting: Option<(GameHour, u64)>,
}

const ECONOMY: &str = "hoi4_economy";
const STATES: &str = "hoi4_states";
const SLOTS: &str = "hoi4_state_slots";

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
    fn tag(&self) -> Option<String> {
        self.economy
            .as_ref()
            .and_then(|(_, e)| e["player"].as_str().map(str::to_string))
    }
    /// Own, fully held states: unexposed first, then infrastructure, then id.
    fn ranked_states(&self, pic: &Picture) -> Vec<(i64, bool)> {
        let Some((_, read)) = &self.states else {
            return Vec::new();
        };
        let tag = self.tag().unwrap_or_default();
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
        let mut rows: Vec<(bool, i64, i64)> = read["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                let ok = |k: &str| r[k].as_str().is_none_or(|o| o == tag);
                ok("owner")
                    && ok("controller")
                    && r["provinces_held_by_others"].as_array().is_none_or(Vec::is_empty)
            })
            .filter_map(|r| {
                let id = r["state_id"].as_i64()?;
                let infra = r["infrastructure"]
                    .as_i64()
                    .or(r["infrastructure_start"].as_i64())
                    .unwrap_or(0);
                Some((front.contains(&id), -infra, id))
            })
            .collect();
        rows.sort();
        rows.into_iter().map(|(e, _, id)| (id, e)).collect()
    }
}

impl Lane for ConstructionLane {
    fn name(&self) -> &'static str {
        "construction"
    }
    fn sections(&self) -> &[&'static str] {
        &["construction", "wars"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        // every hour while factories may be idle: the economy read says
        pic.changed.contains("construction") || self.idle() > 0 || self.economy.is_none()
            || self.economy.as_ref().is_some_and(|(at, _)| pic.hour - *at >= DAY)
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let economy_stale = self
            .economy
            .as_ref()
            .is_none_or(|(at, _)| pic.hour - *at >= DAY || pic.changed.contains("construction"));
        if economy_stale {
            out.push((ECONOMY.to_string(), json!({})));
        }
        if let Some(tag) = self.tag() {
            if self.states.as_ref().is_none_or(|(at, _)| pic.hour - *at >= 5 * DAY) {
                out.push((STATES.to_string(), json!({"query": tag})));
            }
            let ids: Vec<i64> = self.ranked_states(pic).into_iter().map(|(id, _)| id).take(8).collect();
            if !ids.is_empty()
                && self.idle() > 0
                && (ids != self.asked
                    || self.slots.as_ref().is_none_or(|(at, _)| pic.hour - *at >= DAY))
            {
                out.push((SLOTS.to_string(), json!({"state_ids": ids})));
            }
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
        let sig = Self::queue_sig(pic);
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            self.economy = Some((pic.hour, e.clone()));
        }
        if let Some(tag) = self.tag() {
            if let Some(st) = pic.extra(STATES, &json!({"query": tag})) {
                self.states = Some((pic.hour, st.clone()));
            }
        }
        for (k, v) in &pic.extra {
            if k.starts_with(SLOTS) {
                let free: HashMap<i64, i64> = v["states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| Some((r["state_id"].as_i64()?, r["free_slots"].as_i64()?)))
                    .collect();
                self.asked = free.keys().copied().collect();
                self.asked.sort();
                self.slots = Some((pic.hour, free));
            }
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
        if plan["construction"] == json!(false) || has_construction_rows(plan) {
            return d;
        }
        if self
            .waiting
            .is_some_and(|(at, was)| was == sig && pic.hour - at < DAY)
        {
            return d;
        }
        let idle = self.idle();
        if idle <= 0 {
            return d;
        }
        let at_war = pic
            .get("wars")
            .and_then(|w| w["enemies"].as_array().map(|a| !a.is_empty()))
            .unwrap_or(false);
        let (jobs, why) = owners::construction_default(plan, pic.hour, at_war);
        let lines = (idle / 15 + 1).min(5) as usize;
        // the room is read before anything is placed (the slot read comes on the next picture)
        let Some((_, free)) = self.slots.clone() else {
            return d;
        };
        let states = self.ranked_states(pic);
        // an exposed state only when no unexposed state has room
        let calm_room = states
            .iter()
            .any(|(id, exposed)| !exposed && free.get(id).is_some_and(|f| *f > 0));
        let order: Vec<(i64, bool)> = states
            .iter()
            .filter(|(id, exposed)| (!*exposed || !calm_room) && free.get(id).is_some_and(|f| *f > 0))
            .copied()
            .collect();
        let mut used: HashMap<i64, i64> = HashMap::new();
        let mut placed = 0;
        'jobs: for job in jobs.iter().cycle().take(jobs.len() * lines) {
            if placed >= lines {
                break;
            }
            let building = job["building"].as_str().unwrap_or("");
            for (id, exposed) in &order {
                let room = free.get(id).copied().unwrap_or(0) - used.get(id).copied().unwrap_or(0);
                let key = format!("{building}:{id}");
                // one order per building and state an hour (its count carries the rest)
                if room <= 0 || self.held.contains_key(&key) || used.contains_key(id) {
                    continue;
                }
                let count = room.min(job["count"].as_i64().unwrap_or(2).max(lines as i64)).max(1);
                *used.entry(*id).or_insert(0) += count;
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
                    "why": format!("{why}; {idle} civilian factories idle; state {id}: {}, infrastructure rank {}, {} free slots",
                        if *exposed { "on a hostile border (no other state has room)" } else { "not exposed" },
                        states.iter().position(|s| s.0 == *id).unwrap_or(0) + 1,
                        free.get(id).map_or("unread".to_string(), |f| f.to_string()))}));
                d.orders.push(o);
                placed += 1;
                continue 'jobs;
            }
        }
        if placed > 0 {
            self.waiting = Some((pic.hour, sig));
        } else {
            d.records.push(json!({"kind": "hold", "by": "pool:construction", "chose": {"id": "civilian_factories"},
                "why": format!("{idle} civilian factories idle and no own state with room the game has not refused")}));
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
        &["production", "stockpile"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        pic.changed.contains("production")
            || self.economy.as_ref().is_none_or(|(at, _)| pic.hour - *at >= DAY)
            || self.idle(pic) > 0
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        if self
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
        if has_production_rows(plan)
            || self.waiting.is_some_and(|(at, was)| was == sig && pic.hour - at < DAY)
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
