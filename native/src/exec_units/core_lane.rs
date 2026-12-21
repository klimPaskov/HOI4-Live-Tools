//! The unit layer as a lane of the executor core (`exec_core::Lane`, run by `exec_loop::Core`).
//!
//! The lane's own types (core_draft.rs) stay its inner language; this adapter converts at the
//! boundary each hour:
//! - the core's Picture -> the lane's Picture (the same section bodies and extra reads, shared);
//! - the core's outcomes -> the lane's ledger: Applied, Refused, Pending as they are; Deferred (not
//!   sent this hour) frees the order to go again; Diverged("never_seen") (no sign of it in two
//!   pictures) counts as taken, so the settle time decides a resend: no order stays Pending for good;
//! - `intent:guard:<TAG>` memory rows -> the lane's guard set (the core's stop-gap stands down once
//!   a lane named "units" is registered: this one);
//! - the lane's orders -> core orders (objects, cause, value, the sections they rest on); its
//!   records -> the decision record; its coverage rows -> memory (`units:coverage:<TAG>`), mirrored
//!   by the run into the declaration rule's input;
//! - the enemy reader (exec_enemy) runs here once per picture when nothing else put its
//!   estimate in the picture: its expected and worst force per segment and coast are read, never
//!   its attack probability (uncalibrated while `p_trusted` is false: it did not rank outcomes on
//!   the replay).

use serde_json::Value;

use crate::exec_core::{self, Assumption, Decision, Memory, MemoryWrite, Result_};

use super::control::LANE;
use super::core_draft::{self, Outcome, OutcomeResult, Picture, Section};
use super::lane::{UnitsLane, SECTIONS};

#[derive(Default)]
pub struct UnitsCoreLane {
    pub inner: UnitsLane,
    /// the enemy reader, made on the first hour from the plan (`units.enemy_reader: false` turns it off)
    pub enemy: Option<crate::exec_enemy::EnemyReader>,
    enemy_off: bool,
    /// the last hour's report (stage times, counts) for tests and the hour row
    pub last: Option<Value>,
    /// the hour the lane last decided and the guard set it decided with (`due`)
    decided: Option<i64>,
    guards_seen: std::collections::BTreeSet<String>,
}

/// The core's picture as the lane reads it (bodies are shared, nothing is copied).
pub fn picture(p: &exec_core::Picture) -> Picture {
    Picture {
        hour: p.hour,
        generation: p.generation,
        sections: p
            .sections
            .iter()
            .map(|(k, s)| {
                (
                    k.clone(),
                    Section {
                        counter: s.counter,
                        body: s.body.clone(),
                        error: s.error.clone(),
                    },
                )
            })
            .collect(),
        changed: p.changed.clone(),
        extra: p.extra.clone(),
        age_ms: 0,
    }
}

pub fn outcome(o: &exec_core::Outcome) -> Outcome {
    Outcome {
        id: o.id.clone(),
        result: match &o.result {
            Result_::Applied => OutcomeResult::Applied,
            Result_::Refused(c) => OutcomeResult::Refused(c.clone()),
            Result_::Diverged(c) => OutcomeResult::Diverged(c.clone()),
            Result_::Pending => OutcomeResult::Pending,
            Result_::Deferred(c) => OutcomeResult::Deferred(c.clone()),
        },
    }
}

pub fn order(o: &core_draft::Order) -> exec_core::Order {
    let mut c = exec_core::Order::new(LANE, o.id.clone(), &o.tool, o.args.clone());
    c.objects = o.objects.clone();
    if c.objects.is_empty() {
        // an order on an army names it, so two lanes never order one army in the same hour
        if let Some(a) = o.args["army"].as_str().or(o.args["source"].as_str()) {
            c.objects.push(format!("army:{a}"));
        }
        // a group's creation names its armies: two of them in one hour are two orders, never one
        // key the core holds pending (a live bed: two group creations with no objects shared the
        // core's unchanged-cause key; the first was refused army_unknown and every later one was
        // refused "pending since" for 30 game days: no group formed)
        for a in o.args["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            c.objects.push(format!("army:{a}"));
        }
    }
    c.cause = o.cause.clone();
    c.value = o.value;
    // every unit order rests on the armies read of this hour
    c.facts = vec!["armies".into()];
    c
}

fn guards(mem: &dyn Memory, keys: &[String]) -> std::collections::BTreeSet<String> {
    keys.iter()
        .filter(|k| mem.get(k).is_some())
        .filter_map(|k| k.strip_prefix("intent:guard:").map(str::to_string))
        .collect()
}

/// The joiners of the next declaration's war (`intent:joins:<TAG>` rows the declaration check
/// writes from its war-risk read), asked for every neighbour the guard keys name, and every
/// country the read's own list names (`intent:joiners`, guard key or not: a joiner the wars read
/// does not border is no less the war's).
fn joiners(mem: &dyn Memory, keys: &[String]) -> std::collections::BTreeSet<String> {
    let mut out: std::collections::BTreeSet<String> = keys
        .iter()
        .filter_map(|k| k.strip_prefix("intent:guard:"))
        .filter(|t| mem.get(&format!("intent:joins:{t}")).is_some())
        .map(str::to_string)
        .collect();
    if let Some(list) = mem.get("intent:joiners") {
        out.extend(
            list.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string),
        );
    }
    out
}

/// The armies whose starving divisions have a corrective supply action ordered that acts inside
/// their operation (the supply lane's `supply:armies` row of the last game day): their day rows.
pub fn supply_answered(
    mem: &dyn Memory,
    hour: crate::plan_run::GameHour,
) -> std::collections::BTreeMap<String, Value> {
    let Some(row) = mem
        .get(crate::exec_owner_lanes::SUPPLY_ARMIES_ROW)
        .filter(|r| {
            r["hour"]
                .as_i64()
                .is_some_and(|h| hour - h <= super::core_draft::DAY)
        })
    else {
        return Default::default();
    };
    row["armies"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, d)| {
            d["starving"] == serde_json::json!(true)
                && d["helps"] == serde_json::json!(true)
                && d["order"].is_string()
        })
        .map(|(a, d)| (a.clone(), d.clone()))
        .collect()
}

/// The supply each candidate axis of a running operation carries (the supply lane's `supply:axes`
/// row of the last game day): operation -> own border state -> spare divisions (None: UNKNOWN).
pub fn supply_axes(
    mem: &dyn Memory,
    hour: crate::plan_run::GameHour,
) -> std::collections::BTreeMap<String, std::collections::BTreeMap<u32, Option<i64>>> {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeMap<u32, Option<i64>>> =
        Default::default();
    let Some(row) = mem
        .get(crate::exec_owner_lanes::SUPPLY_AXES_ROW)
        .filter(|r| {
            r["hour"]
                .as_i64()
                .is_some_and(|h| hour - h <= super::core_draft::DAY)
        })
    else {
        return out;
    };
    for a in row["axes"].as_array().into_iter().flatten() {
        let (Some(op), Some(s)) = (
            a["op"].as_str(),
            a["from_state"].as_u64().and_then(|x| u32::try_from(x).ok()),
        ) else {
            continue;
        };
        out.entry(op.to_string())
            .or_default()
            .insert(s, a["spare"].as_i64());
    }
    out
}

impl UnitsCoreLane {
    /// The picture with the enemy estimate attached (unless one is there already or it is off).
    fn with_estimate(
        &mut self,
        p: &exec_core::Picture,
        plan: &Value,
    ) -> Option<exec_core::Picture> {
        if self.enemy_off || plan["units"]["enemy_reader"] == serde_json::json!(false) {
            self.enemy_off = true;
            return None;
        }
        if p.extra.keys().any(|k| k.starts_with("enemy_estimate ")) {
            return None;
        }
        let r = self.enemy.get_or_insert_with(|| {
            crate::exec_enemy::EnemyReader::new(
                crate::exec_enemy::Params::from_plan(plan),
                crate::exec_enemy::learn::Learner::default(),
            )
        });
        let est = r.hour(p);
        let mut q = p.clone();
        crate::exec_enemy::attach(&mut q, &est);
        Some(q)
    }

    /// One hour with the guard set already known (tests and the trait call share it).
    pub fn decide_with(
        &mut self,
        p: &exec_core::Picture,
        guard_tags: std::collections::BTreeSet<String>,
        plan: &Value,
        outcomes: &[exec_core::Outcome],
    ) -> Decision {
        self.inner.guards = guard_tags;
        let with = self.with_estimate(p, plan);
        let pic = picture(with.as_ref().unwrap_or(p));
        let outs: Vec<Outcome> = outcomes.iter().map(outcome).collect();
        let rep = self.inner.decide(&pic, plan, &outs);
        self.last = Some(rep.json.clone());
        Decision {
            orders: rep.orders.iter().map(order).collect(),
            writes: rep
                .writes
                .into_iter()
                .map(|(key, value)| MemoryWrite { key, value })
                .collect(),
            requests: Vec::new(),
            records: rep.records,
        }
    }
}

impl exec_core::Lane for UnitsCoreLane {
    fn name(&self) -> &'static str {
        LANE
    }

    fn sections(&self) -> &[&'static str] {
        SECTIONS
    }

    fn extra_reads(&self, pic: &exec_core::Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        self.inner.extra_reads(&picture(pic))
    }

    /// Every hour: units are controlled every game hour, not only when a section changed.
    /// Only on what changed (the hour budget): a section of its own changed, a verdict came in,
    /// the guard rows changed, an order of its own still waits, or a game day passed since the
    /// last decision (the daily reads and the operations' clocks).
    fn due(&self, pic: &exec_core::Picture, mem: &dyn Memory) -> bool {
        let Some(last) = self.decided else {
            return true;
        };
        if pic.hour - last >= 24
            || !self
                .inner
                .mem
                .ledger
                .sent
                .values()
                .all(|s| s.state != super::control::SentState::Pending)
        {
            return true;
        }
        if SECTIONS
            .iter()
            .any(|s| *s != "clock" && pic.changed.contains(*s))
        {
            return true;
        }
        if pic
            .get("orders")
            .is_some_and(|b| b["verdicts"].as_array().is_some_and(|v| !v.is_empty()))
        {
            return true;
        }
        guards(mem, &guard_keys(pic, &Value::Null)) != self.guards_seen
            || joiners(mem, &guard_keys(pic, &Value::Null)) != self.inner.joiners
    }

    fn decide(
        &mut self,
        pic: &exec_core::Picture,
        mem: &dyn Memory,
        plan: &Value,
        outcomes: &[exec_core::Outcome],
        _broken: &[Assumption],
    ) -> Decision {
        let keys = guard_keys(pic, plan);
        let g = guards(mem, &keys);
        self.decided = Some(pic.hour);
        self.guards_seen = guards(mem, &guard_keys(pic, &Value::Null));
        self.inner.joiners = joiners(mem, &keys);
        self.inner.supply_answered = supply_answered(mem, pic.hour);
        self.inner.supply_axes = supply_axes(mem, pic.hour);
        let d = self.decide_with(pic, g.clone(), plan, outcomes);
        super::recorder::hour(pic, &g, &self.inner.joiners, plan, outcomes, &d);
        d
    }
}

/// The guard rows the tick may have written (the core's memory has no key listing: the plan's
/// possible targets and every neighbour the wars read names are asked for).
fn guard_keys(pic: &exec_core::Picture, plan: &Value) -> Vec<String> {
    {
        let mut keys: Vec<String> = Vec::new();
        if let Some(w) = pic.get("wars") {
            for b in w["borders"].as_array().into_iter().flatten() {
                if let Some(t) = b["neighbour_tag"].as_str() {
                    keys.push(format!("intent:guard:{t}"));
                }
            }
            for h in w["hostile_tags"].as_array().into_iter().flatten() {
                if let Some(t) = h["tag"].as_str().or(h.as_str()) {
                    keys.push(format!("intent:guard:{t}"));
                }
            }
        }
        for t in plan["war"]["enemies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            keys.push(format!("intent:guard:{t}"));
        }
        keys
    }
}
