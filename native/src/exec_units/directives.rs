//! THE STRATEGIST'S DIRECTIVES, READ AS PRIORS. The planning model writes `strategy.directives`
//! (operation shape / objective order / not_before / stop, concentration, reserve, invasion
//! go/wait, posture per theatre) and `strategy.queries` into the plan
//! (hoi4_live/planner/strategic.py). This module is their one reader in the runtime:
//!
//! - [`Directives::from_plan`] parses them and decides each one's when / unless / until;
//! - per-consumer views: [`Directives::operation`] (the operation layer), [`Steer::alloc`]
//!   (concentration and reserve for the allocator), [`Directives::posture`] (the lines),
//!   [`Directives::invasion`] (the invasion rule);
//! - [`Steer::hour`] applies them each game hour and judges each prior against the evaluators:
//!   a directive is a prior with a weight, not an override. Where the computation disagrees by
//!   more than `strategy.prior.overrule_margin` x the directive's weight, the runtime follows the
//!   computation and acknowledges `overruled` with both values and the alternative it chose;
//!   otherwise `applied`, or `adapted` with what was done; `cannot_express` names what is lacking;
//! - queries are answered (`query_answer` rows), and the military picture the planner's packet
//!   reads is published once a game day (`strategy_picture` row).
//!
//! The rows travel in the decision record; [`mirror`] copies acks, answers and the picture to
//! RUN/planner/strategy/ (acks.jsonl, answers.jsonl, picture.json) where the planner reads them.
//! Nothing here names a country, a state or a date.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;

use serde_json::{json, Value};

use super::core_draft::{GameHour, Picture, DAY};
use super::front::FrontModel;
use super::ops::{Kind, Operation, Phase};
use super::world::World;

/// Default tolerated gap (attack odds points) between a directive and the evaluators before the
/// computation is followed (plan `strategy.prior.overrule_margin`).
pub const OVERRULE_MARGIN: f64 = 0.15;
/// Default weight of a directive (plan `strategy.prior.weight`; a directive's own `weight` wins).
pub const PRIOR_WEIGHT: f64 = 1.0;

/// What ends a directive's hold on an operation (see [`Steer::end`]).
const HOLD_ENDS: &str = "its until, a newer directive on the subject, an approved operation against its enemy latched or newly due, the enemy's capitulation";

const CUM: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

/// The runtime hour of a game date "Y.M.D" (365-day years counted from year -5000, as the game's
/// raw date is).
pub fn hour_of_date(text: &str) -> Option<GameHour> {
    let t = text
        .trim()
        .trim_start_matches("date")
        .trim()
        .trim_start_matches(">=")
        .trim();
    let p: Vec<i64> = t
        .split('.')
        .take(3)
        .map(|x| x.trim().parse::<i64>())
        .collect::<Result<_, _>>()
        .ok()?;
    if p.len() < 3 || !(1..=12).contains(&p[1]) || !(1..=31).contains(&p[2]) {
        return None;
    }
    Some(((p[0] + 5000) * 365 + CUM[(p[1] - 1) as usize] + p[2] - 1) * DAY)
}

/// (year, month, day) of a runtime hour.
pub fn date_of_hour(hour: GameHour) -> (i64, i64, i64) {
    let days = hour.div_euclid(DAY);
    let y = days.div_euclid(365);
    let rest = days - y * 365;
    let m = (0..12).rev().find(|&i| CUM[i] <= rest).unwrap_or(0);
    (y - 5000, m as i64 + 1, rest - CUM[m] + 1)
}

pub fn date_text(hour: GameHour) -> String {
    let (y, m, d) = date_of_hour(hour);
    format!("{y}.{m}.{d}")
}

/// The planner's day number of a runtime hour (hoi4_live/planner/state.day_of: the proleptic
/// Gregorian ordinal minus one), so the planner's `recent_acks(since_day)` reads runtime acks too.
pub fn planner_day(hour: GameHour) -> i64 {
    let (y, m, d) = date_of_hour(hour);
    // days from civil (Howard Hinnant), shifted to Python's toordinal() - 1
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let unix = era * 146097 + doe - 719468;
    unix + 719162
}

/// A predicate as the directives write it: null/true/false, "date >= Y.M.D" or "Y.M.D",
/// at_war_with:TAG, not_at_war_with:TAG, controls_state:N, {all}, {any}, {not}. None: not
/// decidable here (the directive stays in force, as the planner treats it).
pub fn holds(c: &Value, w: &World, hour: GameHour) -> Option<bool> {
    match c {
        Value::Null => Some(true),
        Value::Bool(b) => Some(*b),
        Value::String(s) => {
            let s = s.trim();
            if let Some(t) = s.strip_prefix("at_war_with:") {
                Some(w.enemies.contains(t))
            } else if let Some(t) = s.strip_prefix("not_at_war_with:") {
                Some(!w.enemies.contains(t))
            } else if let Some(n) = s.strip_prefix("controls_state:") {
                n.trim().parse::<u32>().ok().map(|n| w.is_own(n))
            } else if s.starts_with("date") || s.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                hour_of_date(s).map(|h| hour >= h)
            } else {
                None
            }
        }
        Value::Array(a) => all(a, w, hour),
        Value::Object(o) => {
            if let Some(a) = o.get("all").and_then(Value::as_array) {
                all(a, w, hour)
            } else if let Some(a) = o.get("any").and_then(Value::as_array) {
                let v: Vec<Option<bool>> = a.iter().map(|x| holds(x, w, hour)).collect();
                if v.contains(&Some(true)) {
                    Some(true)
                } else if v.iter().all(|x| *x == Some(false)) {
                    Some(false)
                } else {
                    None
                }
            } else if let Some(x) = o.get("not") {
                holds(x, w, hour).map(|b| !b)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn all(a: &[Value], w: &World, hour: GameHour) -> Option<bool> {
    let v: Vec<Option<bool>> = a.iter().map(|x| holds(x, w, hour)).collect();
    if v.contains(&Some(false)) {
        Some(false)
    } else if v.iter().all(|x| *x == Some(true)) {
        Some(true)
    } else {
        None
    }
}

/// One directive as the plan holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Directive {
    pub id: String,
    pub kind: String,
    pub raw: Value,
    /// in force now (when holds or is undecidable, unless does not hold, until has not held)
    pub active: bool,
    /// why it is not in force (empty when it is)
    pub why_not: String,
    pub weight: f64,
}

/// The operation layer's view of an operation directive.
#[derive(Clone, Debug, PartialEq)]
pub struct OpPrior {
    pub id: String,
    pub enemy: String,
    pub shape: String,
    pub objectives: Vec<u32>,
    pub not_before: Option<GameHour>,
    pub stop: Value,
    pub weight: f64,
}

/// The lines' view of a posture directive.
#[derive(Clone, Debug, PartialEq)]
pub struct PostureView {
    pub id: String,
    pub posture: String,
    pub line: Vec<u32>,
    pub weight: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Directives {
    pub list: Vec<Directive>,
    pub margin: f64,
}

fn ids(v: &Value) -> Vec<u32> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            x.as_u64()
                .map(|n| n as u32)
                .or_else(|| x.as_str()?.parse().ok())
        })
        .collect()
}

impl Directives {
    /// `strategy.directives` of the plan in force, each with its condition decided now.
    pub fn from_plan(plan: &Value, w: &World, hour: GameHour) -> Directives {
        let pr = &plan["strategy"]["prior"];
        let margin = pr["overrule_margin"]
            .as_f64()
            .filter(|x| *x >= 0.0)
            .unwrap_or(OVERRULE_MARGIN);
        let wdef = pr["weight"]
            .as_f64()
            .filter(|x| *x >= 0.0)
            .unwrap_or(PRIOR_WEIGHT);
        let mut list = Vec::new();
        for (i, d) in plan["strategy"]["directives"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(kind) = d["kind"].as_str() else {
                continue;
            };
            let id = d["id"]
                .as_str()
                .map_or_else(|| format!("{kind}_{i}"), str::to_string);
            let (mut active, mut why_not) = (true, String::new());
            if !d["until"].is_null() && holds(&d["until"], w, hour) == Some(true) {
                (active, why_not) = (false, "until holds: ended".into());
            } else if !d["when"].is_null() && holds(&d["when"], w, hour) == Some(false) {
                (active, why_not) = (false, "waits for when".into());
            } else if !d["unless"].is_null() && holds(&d["unless"], w, hour) == Some(true) {
                (active, why_not) = (false, "unless holds".into());
            }
            let weight = d["weight"].as_f64().filter(|x| *x >= 0.0).unwrap_or(wdef);
            list.push(Directive {
                id,
                kind: kind.to_string(),
                raw: d.clone(),
                active,
                why_not,
                weight,
            });
        }
        Directives { list, margin }
    }

    fn of<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Directive> + 'a {
        self.list.iter().filter(move |d| d.active && d.kind == kind)
    }

    /// The operation directive on this enemy (the last one written wins).
    pub fn operation(&self, enemy: &str) -> Option<OpPrior> {
        self.of("operation")
            .filter(|d| d.raw["enemy"].as_str() == Some(enemy))
            .last()
            .map(|d| OpPrior {
                id: d.id.clone(),
                enemy: enemy.to_string(),
                shape: d.raw["shape"].as_str().unwrap_or("").to_string(),
                objectives: ids(&d.raw["objectives"]),
                not_before: d.raw["not_before"]
                    .as_str()
                    .or(d.raw["start"].as_str())
                    .and_then(hour_of_date),
                stop: d.raw["stop"].clone(),
                weight: d.weight,
            })
    }

    /// Concentration targets: (directive id, target, domains, share).
    pub fn concentration(&self) -> Vec<(String, String, Vec<String>, Option<f64>)> {
        self.of("concentration")
            .map(|d| {
                let of: Vec<String> = d.raw["of"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect();
                (
                    d.id.clone(),
                    d.raw["target"].as_str().unwrap_or("").to_string(),
                    if of.is_empty() {
                        vec!["divisions".into()]
                    } else {
                        of
                    },
                    d.raw["share"].as_f64(),
                )
            })
            .collect()
    }

    /// The posture for a theatre (an enemy tag, or a front named by its tag).
    pub fn posture(&self, enemy: &str) -> Option<PostureView> {
        self.of("posture")
            .filter(|d| d.raw["enemy"].as_str().or(d.raw["front"].as_str()) == Some(enemy))
            .last()
            .map(|d| PostureView {
                id: d.id.clone(),
                posture: d.raw["posture"].as_str().unwrap_or("").into(),
                line: ids(&d.raw["line"]),
                weight: d.weight,
            })
    }

    /// The invasion directive on a target state: Some(true) go, Some(false) wait.
    pub fn invasion(&self, state: u32) -> Option<(String, bool, Value)> {
        self.of("invasion")
            .filter(|d| d.raw["target_state"].as_u64() == Some(state as u64))
            .last()
            .map(|d| {
                (
                    d.id.clone(),
                    d.raw["go"] == json!(true),
                    d.raw["wait_for"].clone(),
                )
            })
    }

    /// The reserve share the strategist wants (commit = 0).
    pub fn reserve_share(&self) -> Option<f64> {
        self.of("reserve").last().and_then(|d| {
            if d.raw["commit"] == json!(true) {
                Some(0.0)
            } else {
                d.raw["share"].as_f64()
            }
        })
    }
}

/// The evaluator's verdict on a prior: the computed figure against what the prior needs.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// the computation agrees (computed >= need)
    Applied,
    /// below what is needed, within the tolerated gap: followed, with the gap said
    Adapted(f64),
    /// below by more than margin x weight: the computation is followed
    Overruled(f64),
}

/// A prior that needs `need` against a computed `got` (odds): tolerated gap = margin x weight.
pub fn judge(need: f64, got: f64, margin: f64, weight: f64) -> Verdict {
    let gap = need - got;
    if gap <= 0.0 {
        Verdict::Applied
    } else if gap <= margin * weight {
        Verdict::Adapted(gap)
    } else {
        Verdict::Overruled(gap)
    }
}

/// An ack row as strategic.py writes it (id, kind, status, why, alternative, keys, lacks?), with
/// the day and the runtime's values; travels as a decision row and is mirrored to acks.jsonl.
pub fn ack(
    d: &Directive,
    status: &str,
    why: &str,
    alternative: Value,
    values: Value,
    lacks: Option<&str>,
    hour: GameHour,
) -> Value {
    let mut a = json!({"id": d.id, "kind": d.kind, "status": status, "why": why, "alternative": alternative,
        "keys": ["strategy.directives"], "by": "runtime", "values": values, "update": d.raw["update"],
        "day": planner_day(hour), "date": date_text(hour)});
    if let Some(l) = lacks {
        a["lacks"] = json!(l);
    }
    if let Some(i) = d.raw["intent"].as_str() {
        a["intent"] = json!(i.chars().take(200).collect::<String>());
    }
    let kind = if status == "overruled" {
        "directive_overruled"
    } else {
        "directive_ack"
    };
    json!({"kind": kind, "hour": hour, "directive": d.id, "chosen": status, "reason": why, "ack": a})
}

/// The best attack odds (expected enemy) and the worst defence odds on an enemy's borders.
pub fn front_odds(m: &FrontModel, tag: &str) -> Option<(f64, f64, f64, usize)> {
    let segs: Vec<&super::front::Segment> = m.segments.iter().filter(|s| s.tag == tag).collect();
    if segs.is_empty() {
        return None;
    }
    let att = segs.iter().map(|s| s.attack_mean.p).fold(0.0, f64::max);
    let def = segs.iter().map(|s| s.defend.p).fold(1.0, f64::min);
    let planning = segs.iter().map(|s| s.planning).sum::<f64>() / segs.len() as f64;
    Some((att, def, planning, segs.len()))
}

/// The runtime's memory of the strategist's directives: what was last said per directive (a new
/// ack only when the outcome changes), the operations it holds, queries answered, the picture day.
#[derive(Clone, Debug, Default)]
pub struct Steer {
    pub now: Directives,
    said: BTreeMap<String, String>,
    /// operation id -> (why the strategist's directive holds it in Prepare this hour, what ends it)
    pub waits: BTreeMap<String, (String, String)>,
    /// enemies whose operation the strategist stopped (a new one waits while the stop stands)
    pub stopped: BTreeSet<String>,
    answered: BTreeSet<String>,
    picture_day: Option<GameHour>,
    /// directive (id and text) -> the approved operations against its subject already due when it
    /// was first read (its situation at birth: one becoming due after it ends a hold)
    born: BTreeMap<String, BTreeSet<String>>,
    /// directive (id and text) -> (ack status, why it ended): an end without `until` is for good
    pub ended: BTreeMap<String, (String, String)>,
    /// operation id -> the approved plan's standing behind it this hour ([`plan_authority`])
    authority: BTreeMap<String, String>,
    /// operation id -> the approved plan's authority over a directive's wait this hour (the
    /// directive id and the operation's standing)
    pub overruled: BTreeMap<String, (String, String)>,
    /// a hold on named states this hour: (enemy, states, at war with it)
    pub hold_lines: Vec<(String, Vec<u32>, bool)>,
    /// operation id -> (rule, the hour its wait began, the game day last written)
    waited: BTreeMap<String, (String, GameHour, i64)>,
}

/// An operation the approved plan stands behind (a plan row, or the plan's declared war), not
/// one the runtime computed.
pub fn approved(o: &Operation) -> bool {
    o.source.starts_with("plan operations[") || o.source.starts_with("the plan's declared war")
}

/// THE APPROVED PLAN STANDS ABOVE A PLANNER DIRECTIVE (a campaign: the planner model wrote a hold
/// on one enemy without an end; every operation against that enemy waited in Prepare, the
/// approved plan's operation latched at odds 0.99 never started, and 153 divisions stood five
/// weeks): an approved operation that is due and whose execute condition holds or has latched
/// is never kept in Prepare by a directive. Some(standing) when it is such an operation.
pub fn plan_authority(o: &Operation, w: &World, plan: &Value) -> Option<String> {
    if !approved(o) || !o.due || o.phase != Phase::Prepare {
        return None;
    }
    if o.execute_latched {
        return Some(format!(
            "the approved plan's operation {} is due and its execute condition {} has latched",
            o.id, o.go
        ));
    }
    (super::lane::go_of(&o.go, w, plan, &o.id) == Some(true)).then(|| {
        format!(
            "the approved plan's operation {} is due and its execute condition {} holds",
            o.id, o.go
        )
    })
}

fn subject(d: &Directive) -> Option<String> {
    d.raw["enemy"]
        .as_str()
        .or(d.raw["front"].as_str())
        .or(d.raw["target"].as_str())
        .map(str::to_string)
        .or_else(|| d.raw["target_state"].as_u64().map(|s| format!("state:{s}")))
}

/// Whether a directive holds operations back (a posture hold or withdraw, an operation shape hold).
fn is_hold(d: &Directive) -> bool {
    (d.kind == "posture" && matches!(d.raw["posture"].as_str(), Some("hold" | "withdraw")))
        || (d.kind == "operation" && d.raw["shape"].as_str() == Some("hold"))
}

fn op_view(o: &Operation) -> Value {
    json!({"id": o.id, "enemies": o.enemies, "phase": format!("{:?}", o.phase), "shape": o.method,
        "sea": o.kind == Kind::Sea, "objectives": o.axes.iter().flat_map(|a| a.objectives.iter().take(3).copied()).collect::<Vec<_>>(),
        "armies": o.armies().len(), "outcome": o.outcome, "value": o.assess.value_prev, "progress": o.assess.progress})
}

impl Steer {
    /// Does a directive hold this operation in Prepare this hour?
    pub fn waits(&self, op: &str) -> bool {
        self.waits.contains_key(op)
    }

    /// The directive's wait on this operation: (rule, what ends it).
    pub fn wait_of(&self, op: &str) -> Option<(String, String)> {
        self.waits.get(op).cloned()
    }

    /// Holds the operation in Prepare for a directive, unless the approved plan stands behind it
    /// (then the directive is overruled for it). True when held.
    fn hold(&mut self, o: &Operation, d: &Directive, rule: String, ends: &str) -> bool {
        if let Some(why) = self.authority.get(&o.id) {
            self.overruled
                .insert(o.id.clone(), (d.id.clone(), why.clone()));
            return false;
        }
        self.waits.insert(o.id.clone(), (rule, ends.to_string()));
        true
    }

    /// EVERY WAIT SPEAKS (the campaign above: the gate that kept the operation in Prepare wrote
    /// nothing for seven months): whatever keeps an operation in Prepare this hour (`wait`: the
    /// rule, why, what would end it; None: nothing holds it) is one `operation_wait` row on each
    /// change and once a game day while it lasts, with its inputs; its end is a row too. A wait on
    /// an operation that is due with its execute condition holding or latched, its enemy at war,
    /// lasting over a game day, is a fault naming its cause, once a game day.
    pub fn speak_wait(
        &mut self,
        o: &Operation,
        wait: Option<(String, String, String)>,
        raw_go: Option<bool>,
        hour: GameHour,
    ) -> Vec<Value> {
        let mut rows = Vec::new();
        let day = hour.div_euclid(DAY);
        let inputs = json!({"phase": format!("{:?}", o.phase), "due": o.due, "latched": o.execute_latched, "enemy_fighting": o.enemy_fighting,
            "execute_on": o.go, "execute_on_read": match raw_go { Some(b) => json!(b), None => json!("UNKNOWN") }, "approved": approved(o)});
        let Some((rule, why, ends)) = wait else {
            if let Some((rule, since, _)) = self.waited.remove(&o.id) {
                rows.push(json!({"kind": "operation_wait", "operation": o.id, "hour": hour, "chosen": "ended", "rule": rule, "since": since,
                    "inputs": inputs, "reason": format!("the wait ({rule}) no longer holds the operation")}));
            }
            return rows;
        };
        let prev = self.waited.get(&o.id).cloned();
        let since = prev.as_ref().map_or(hour, |p| p.1);
        if prev.as_ref().is_some_and(|p| p.0 == rule && p.2 == day) {
            return rows;
        }
        self.waited.insert(o.id.clone(), (rule.clone(), since, day));
        rows.push(json!({"kind": "operation_wait", "operation": o.id, "hour": hour, "chosen": "wait", "rule": rule, "since": since,
            "days": (hour - since) as f64 / DAY as f64, "ends_when": ends, "inputs": inputs, "reason": why}));
        let ready = o.due && (o.execute_latched || raw_go == Some(true)) && o.enemy_fighting;
        if ready && hour - since > DAY {
            rows.push(json!({"kind": "fault", "fault": "due_operation_waits", "code": "due_operation_waits", "operation": o.id, "hour": hour,
                "since": since, "rule": rule, "ends_when": ends, "inputs": inputs,
                "reason": format!("the operation is due, its execute condition holds and its enemy is at war, and it has waited in Prepare over a game day: {why}")}));
        }
        rows
    }

    /// The `overruled` answer to the model when the approved plan overrode this directive's wait.
    fn say_overruled(&mut self, d: &Directive, hour: GameHour, out: &mut Vec<Value>) -> bool {
        let over: Vec<(String, String)> = self
            .overruled
            .iter()
            .filter(|(_, (id, _))| *id == d.id)
            .map(|(o, (_, why))| (o.clone(), why.clone()))
            .collect();
        if over.is_empty() {
            return false;
        }
        let why = format!("the approved plan stands above a directive: {}; a directive shapes how an operation is fought and where idle divisions stand, it does not keep a due operation from starting",
            over.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join("; "));
        self.say(
            d,
            "overruled",
            &why,
            json!({"chosen": "start", "operations": over.iter().map(|x| &x.0).collect::<Vec<_>>()}),
            json!({"operations": over.iter().map(|x| &x.0).collect::<Vec<_>>()}),
            None,
            hour,
            out,
        );
        true
    }

    /// A DIRECTIVE WITHOUT `until` DOES NOT LIVE FOR EVER (the hold above stood seven months): it
    /// ends when the situation it was written for has changed — a newer directive on the same
    /// subject, its enemy capitulated, and for a hold: an approved operation against its enemy
    /// latched or became due after it was written, or its named states are ours and border that
    /// enemy no longer. Never by a count of days. An ended directive stays ended (its text and id).
    fn end(&mut self, w: &World, m: &FrontModel, ops: &[Operation]) {
        for i in 0..self.now.list.len() {
            let d = self.now.list[i].clone();
            let key = format!("{}|{}", d.id, d.raw);
            let subj = subject(&d);
            if !self.ended.contains_key(&key) {
                let against: Vec<&Operation> = ops
                    .iter()
                    .filter(|o| approved(o) && subj.as_ref().is_some_and(|t| o.enemies.contains(t)))
                    .collect();
                let due_now: BTreeSet<String> = against
                    .iter()
                    .filter(|o| o.due)
                    .map(|o| o.id.clone())
                    .collect();
                let born = self.born.entry(key.clone()).or_insert(due_now).clone();
                let newer = subj.as_ref().and_then(|t| {
                    self.now.list[i + 1..]
                        .iter()
                        .find(|e| e.kind == d.kind && subject(e).as_ref() == Some(t))
                });
                let line = ids(&d.raw["line"]);
                let why: Option<(&str, String)> = if let Some(e) = newer {
                    Some((
                        "adapted",
                        format!(
                            "ended: the newer directive {} on the same subject replaces it",
                            e.id
                        ),
                    ))
                } else if !d.raw["until"].is_null() {
                    None
                } else if let Some(t) = subj.as_ref().filter(|t| w.capitulated.contains(*t)) {
                    Some(("adapted", format!("ended: {t} capitulated")))
                } else if !is_hold(&d) {
                    None
                } else if let Some(o) = against.iter().find(|o| o.execute_latched) {
                    Some(("overruled", format!("ended: the approved plan's operation {} has latched (its execute condition {} held): a hold does not keep it from starting", o.id, o.go)))
                } else if let Some(o) = against.iter().find(|o| o.due && !born.contains(&o.id)) {
                    Some(("overruled", format!("ended: the approved plan's operation {} became due after the hold was written", o.id)))
                } else if !line.is_empty()
                    && line.iter().all(|s| w.is_own(*s))
                    && !m.segments.iter().any(|g| {
                        subj.as_deref() == Some(g.tag.as_str()) && line.contains(&g.own_state)
                    })
                {
                    Some((
                        "adapted",
                        format!(
                            "ended: its states {line:?} are ours and border {} no longer",
                            subj.clone().unwrap_or_default()
                        ),
                    ))
                } else {
                    None
                };
                if let Some((st, r)) = why {
                    self.ended.insert(key.clone(), (st.to_string(), r));
                }
            }
            if let Some((_, r)) = self.ended.get(&key) {
                self.now.list[i].active = false;
                self.now.list[i].why_not = r.clone();
            }
        }
    }

    /// The allocator's view: concentration targets join the focus; the reserve share as wanted.
    pub fn alloc(&self, ap: &mut super::alloc::AllocParams) {
        for (_, t, of, _) in self.now.concentration() {
            if of.iter().any(|d| d == "divisions") && !t.is_empty() && !self.stopped.contains(&t) {
                ap.focus.insert(t);
            }
        }
        // a hold on named states facing an enemy at peace: that border's war need stands
        for (t, _, at_war) in &self.hold_lines {
            if !at_war && !self.stopped.contains(t) {
                ap.war_due.insert(t.clone());
            }
        }
        if let Some(s) = self.now.reserve_share() {
            ap.reserve_share = s.clamp(0.0, 1.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn say(
        &mut self,
        d: &Directive,
        status: &str,
        why: &str,
        alt: Value,
        values: Value,
        lacks: Option<&str>,
        hour: GameHour,
        out: &mut Vec<Value>,
    ) {
        let sig = format!("{status}|{why}|{alt}");
        if self.said.get(&d.id) != Some(&sig) {
            self.said.insert(d.id.clone(), sig);
            out.push(ack(d, status, why, alt, values, lacks, hour));
        }
    }

    /// One game hour: read the directives, steer the operations, judge each prior, answer the
    /// queries and publish the picture once a day. `attack_confidence`: the front's attack line.
    #[allow(clippy::too_many_arguments)]
    pub fn hour(
        &mut self,
        plan: &Value,
        w: &World,
        m: &FrontModel,
        ops: &mut [Operation],
        pic: &Picture,
        hour: GameHour,
        attack_confidence: f64,
        out: &mut Vec<Value>,
    ) {
        self.now = Directives::from_plan(plan, w, hour);
        self.end(w, m, ops);
        self.waits.clear();
        self.overruled.clear();
        self.hold_lines.clear();
        self.authority = ops
            .iter()
            .filter_map(|o| plan_authority(o, w, plan).map(|s| (o.id.clone(), s)))
            .collect();
        let dirs = self.now.list.clone();
        let margin = self.now.margin;
        for d in &dirs {
            if !d.active {
                if let Some((st, why)) = self.ended.get(&format!("{}|{}", d.id, d.raw)).cloned() {
                    let alt = if st == "overruled" {
                        json!({"chosen": "start"})
                    } else {
                        Value::Null
                    };
                    self.say(d, &st, &why, alt, Value::Null, None, hour, out);
                    continue;
                }
                if matches!(
                    d.kind.as_str(),
                    "operation" | "concentration" | "reserve" | "invasion" | "posture"
                ) {
                    self.say(
                        d,
                        "adapted",
                        &format!(
                            "kept, not in force now ({}); applied when its condition holds",
                            d.why_not
                        ),
                        Value::Null,
                        Value::Null,
                        None,
                        hour,
                        out,
                    );
                }
                continue;
            }
            match d.kind.as_str() {
                "operation" => self.operation(d, w, m, ops, hour, attack_confidence, margin, out),
                "posture" => self.posture(d, m, ops, hour, attack_confidence, margin, out),
                "concentration" => {
                    let t = d.raw["target"].as_str().unwrap_or("");
                    let (_, _, of, _) = self
                        .now
                        .concentration()
                        .into_iter()
                        .find(|c| c.0 == d.id)
                        .unwrap_or_default();
                    let unread: Vec<&String> = of.iter().filter(|x| *x != "divisions").collect();
                    let lacks = (!unread.is_empty()).then(|| {
                        format!(
                            "a concentration reader for {} (exec_air / supply / navy)",
                            unread
                                .iter()
                                .map(|s| s.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    });
                    if m.fronts.iter().any(|f| f.tag == t) || w.enemies.contains(t) {
                        let why = format!("the allocation's focus holds {t}: its borders get what the objective needs before the rest");
                        let st = if lacks.is_some() {
                            "adapted"
                        } else {
                            "applied"
                        };
                        self.say(
                            d,
                            st,
                            &why,
                            Value::Null,
                            json!({"odds": front_odds(m, t).map(|x| x.0)}),
                            lacks.as_deref(),
                            hour,
                            out,
                        );
                    } else if w.groups.iter().any(|g| g.name == t) {
                        self.say(
                            d,
                            "cannot_express",
                            "an army group target",
                            Value::Null,
                            Value::Null,
                            Some("alloc.rs: a quota weight per army group"),
                            hour,
                            out,
                        );
                    } else {
                        self.say(
                            d,
                            "adapted",
                            &format!("no border with {t} yet: joins the focus when one exists"),
                            Value::Null,
                            Value::Null,
                            lacks.as_deref(),
                            hour,
                            out,
                        );
                    }
                }
                "reserve" => {
                    let s = self.now.reserve_share();
                    let why = match s {
                        Some(s) => format!(
                            "the allocation keeps {:.0}% of the free force back",
                            s * 100.0
                        ),
                        None => "armies named: war.reserve carries them".into(),
                    };
                    self.say(
                        d,
                        "applied",
                        &why,
                        Value::Null,
                        json!({"reserve_share": s}),
                        None,
                        hour,
                        out,
                    );
                }
                "invasion" => {
                    let st = d.raw["target_state"].as_u64().unwrap_or(0);
                    let row = plan["invasions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|r| r["target_state"].as_u64() == Some(st));
                    let gates = pic.extra_of("hoi4_invasion_gates").next();
                    let gate = gates
                        .and_then(|b| {
                            b["orders"]
                                .as_array()
                                .or(b["invasions"].as_array())
                                .or(b.as_array())
                        })
                        .and_then(|rows| {
                            rows.iter()
                                .find(|r| {
                                    r["target_state"].as_u64().or(r["state"].as_u64()) == Some(st)
                                })
                                .cloned()
                        });
                    match row {
                        None => self.say(
                            d,
                            "cannot_express",
                            "no invasion row for its state",
                            Value::Null,
                            Value::Null,
                            Some("an invasion row for the target state (from_state, armies)"),
                            hour,
                            out,
                        ),
                        Some(r) => {
                            let go = d.raw["go"] == json!(true);
                            let ready = gate
                                .as_ref()
                                .and_then(|g| g["ready"].as_bool().or(g["ok"].as_bool()));
                            if go && ready == Some(false) {
                                self.say(d, "overruled", "go asked, the invasion gates are closed: the landing waits for them", json!({"chosen": "wait for the gates"}),
                                    json!({"prior": "go", "gates": gate}), None, hour, out);
                            } else {
                                let why = if go {
                                    "go: the invasion rule executes it when its gates open"
                                } else {
                                    "wait: the invasion rule waits for its condition"
                                };
                                self.say(
                                    d,
                                    "applied",
                                    why,
                                    Value::Null,
                                    json!({"execute_when": r["execute_when"], "gates": gate}),
                                    None,
                                    hour,
                                    out,
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.answer(plan, w, m, ops, pic, hour, out);
        if self.picture_day.is_none_or(|h| hour - h >= DAY) {
            self.picture_day = Some(hour);
            out.push(picture(w, m, ops, pic, plan, hour));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn operation(
        &mut self,
        d: &Directive,
        w: &World,
        m: &FrontModel,
        ops: &mut [Operation],
        hour: GameHour,
        conf: f64,
        margin: f64,
        out: &mut Vec<Value>,
    ) {
        let enemy = d.raw["enemy"].as_str().unwrap_or("").to_string();
        let Some(p) = self.now.operation(&enemy) else {
            return;
        };
        let mine: Vec<usize> = ops
            .iter()
            .enumerate()
            .filter(|(_, o)| o.owns() && o.enemies.contains(&enemy))
            .map(|(i, _)| i)
            .collect();
        let odds = front_odds(m, &enemy);
        let mut did: Vec<String> = Vec::new();
        let mut lacks: Option<String> = None;
        // stop: the strategist's end of the operation (the release keeps the ground taken)
        if !p.stop.is_null() && holds(&p.stop, w, hour) == Some(true) {
            for &i in &mine {
                ops[i].displace(hour, &format!("the strategist's stop ({})", p.id));
            }
            self.stopped.insert(enemy.clone());
            self.say(
                d,
                "applied",
                &format!("stop holds: the operation against {enemy} is released, a new one waits"),
                Value::Null,
                json!({"released": mine.len()}),
                None,
                hour,
                out,
            );
            return;
        }
        self.stopped.remove(&enemy);
        if mine.is_empty() {
            self.say(d, "adapted", &format!("no operation against {enemy} yet: shape, objectives and not_before apply when one starts"), Value::Null, json!({"odds": odds.map(|x| x.0)}), None, hour, out);
            return;
        }
        if let Some(nb) = p.not_before.filter(|nb| hour < *nb) {
            for &i in &mine {
                if ops[i].phase == Phase::Prepare {
                    self.hold(
                        &ops[i],
                        d,
                        format!("directive {}: not_before {}", d.id, date_text(nb)),
                        &format!("the date {}", date_text(nb)),
                    );
                }
            }
            did.push(format!("held in Prepare until {}", date_text(nb)));
        }
        // the shape onto the method; the computation's pocket record can overrule it
        let mut over: Option<(String, Value, Value)> = None;
        for &i in &mine {
            let o = &mut ops[i];
            match p.shape.as_str() {
                "encirclement" if o.method != "pockets" => {
                    over = Some((format!("encirclement asked; the operation layer gave pockets up ({} failed) or they are not offered", o.pocket_failures),
                        json!({"chosen": o.method}), json!({"prior": "encirclement", "computed": o.method, "pocket_failures": o.pocket_failures})));
                }
                "encirclement" => did.push("pockets (the encirclement method)".into()),
                "broad" if o.method != "broad" => {
                    o.method = "broad";
                    did.push("broad front instead of pockets".into());
                }
                "broad" => did.push("broad front".into()),
                "hold" => {
                    if o.phase == Phase::Prepare {
                        if self.hold(o, d, format!("directive {}: shape hold", d.id), HOLD_ENDS) {
                            did.push("held in Prepare (hold)".into());
                        }
                    } else {
                        lacks = Some("a hold that halts a running attack short of its stop".into());
                    }
                }
                "spearhead" => {
                    lacks = Some("ops.rs: a narrow-axis (spearhead) method".into());
                    did.push(format!("method {} kept", o.method));
                }
                _ => {}
            }
        }
        // the objectives' order: listed states first on each axis's route, in the given order
        if !p.objectives.is_empty() {
            let mut on = 0;
            for &i in &mine {
                for ax in ops[i].axes.iter_mut() {
                    let first: Vec<u32> = p
                        .objectives
                        .iter()
                        .copied()
                        .filter(|s| ax.objectives.contains(s))
                        .collect();
                    if !first.is_empty() {
                        on += first.len();
                        let rest: Vec<u32> = ax
                            .objectives
                            .iter()
                            .copied()
                            .filter(|s| !first.contains(s))
                            .collect();
                        ax.objectives = first.into_iter().chain(rest).collect();
                    }
                }
            }
            if on > 0 {
                did.push(format!("objectives reordered ({on} on the routes)"));
            } else {
                did.push(
                    "no listed objective is on a computed route: the computed route kept".into(),
                );
            }
        }
        // an offensive shape against odds the evaluators call too low
        if over.is_none()
            && p.shape != "hold"
            && mine.iter().any(|&i| ops[i].phase == Phase::Prepare)
        {
            if let Some((att, ..)) = odds {
                match judge(conf, att, margin, p.weight) {
                    Verdict::Overruled(gap) => {
                        for &i in &mine {
                            if ops[i].phase == Phase::Prepare {
                                self.hold(&ops[i], d, format!("directive {}: attack odds {att:.2} under the line {conf:.2}", d.id), "the attack odds come within the tolerated gap of the line");
                            }
                        }
                        over = Some((format!("attack odds {att:.2} are {gap:.2} under the line {conf:.2} (tolerated {:.2}): the operation waits", margin * p.weight),
                            json!({"chosen": "wait in Prepare"}), json!({"prior": p.shape, "attack_odds": att, "line": conf, "margin": margin, "weight": p.weight})));
                    }
                    Verdict::Adapted(gap) => did.push(format!(
                        "attack odds {att:.2} are {gap:.2} under the line; the prior carries it"
                    )),
                    Verdict::Applied => {}
                }
            }
        }
        if self.say_overruled(d, hour, out) {
            return;
        }
        if let Some((why, alt, vals)) = over {
            self.say(d, "overruled", &why, alt, vals, None, hour, out);
            return;
        }
        let st = if lacks.is_some()
            || did
                .iter()
                .any(|x| x.contains("kept") || x.contains("under the line"))
        {
            "adapted"
        } else {
            "applied"
        };
        let why = if did.is_empty() {
            "the operation runs as asked".to_string()
        } else {
            did.join("; ")
        };
        self.say(d, st, &why, Value::Null, json!({"operations": mine.iter().map(|&i| ops[i].id.clone()).collect::<Vec<_>>(), "odds": odds.map(|x| x.0)}), lacks.as_deref(), hour, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn posture(
        &mut self,
        d: &Directive,
        m: &FrontModel,
        ops: &mut [Operation],
        hour: GameHour,
        conf: f64,
        margin: f64,
        out: &mut Vec<Value>,
    ) {
        let Some(t) = d.raw["enemy"]
            .as_str()
            .or(d.raw["front"].as_str())
            .map(str::to_string)
        else {
            // a posture for all fronts: war.posture (the planner already set it)
            self.say(
                d,
                "applied",
                "war.posture carries it for every front",
                Value::Null,
                Value::Null,
                None,
                hour,
                out,
            );
            return;
        };
        let Some(p) = self.now.posture(&t) else {
            return;
        };
        let odds = front_odds(m, &t);
        let mine: Vec<usize> = ops
            .iter()
            .enumerate()
            .filter(|(_, o)| o.owns() && o.enemies.contains(&t))
            .map(|(i, _)| i)
            .collect();
        match p.posture.as_str() {
            // A HOLD MEANS WHAT IT NAMES (the campaign above: a hold on two border states became a
            // wait for the whole war against that enemy): with a line its states are held — their
            // border's need stands in the allocation — and no operation waits for it
            "hold" if !p.line.is_empty() => {
                let at_war = m.segments.iter().any(|g| g.tag == t && g.relation != super::front::Relation::Peace);
                self.hold_lines.push((t.clone(), p.line.clone(), at_war));
                let held: Vec<Value> = p.line.iter().map(|s| {
                    let g: Vec<&super::front::Segment> = m.segments.iter().filter(|g| g.own_state == *s && g.tag == t).collect();
                    json!({"state": s, "own": g.iter().map(|g| g.own.len()).sum::<usize>(), "need": g.iter().map(|g| g.need.max(g.need_if_war)).sum::<usize>(), "on_border": !g.is_empty()})
                }).collect();
                let how = if at_war { "the border is at war: the allocation holds it at its need" } else { "its border's war need stands in the allocation before the war" };
                self.say(d, "applied", &format!("a hold on the states {:?} facing {t}: they are held ({how}); the operations against {t} are not held by it", p.line), Value::Null,
                    json!({"states": held, "operations": mine.iter().map(|&i| ops[i].id.clone()).collect::<Vec<_>>(), "defend_odds": odds.map(|x| x.1)}), None, hour, out);
            }
            "hold" => {
                let mut held = 0;
                for &i in &mine {
                    if ops[i].phase == Phase::Prepare && self.hold(&ops[i], d, format!("directive {}: posture hold on {t}", d.id), HOLD_ENDS) {
                        held += 1;
                    }
                }
                if self.say_overruled(d, hour, out) {
                    return;
                }
                let running = mine.iter().filter(|&&i| ops[i].phase != Phase::Prepare).count();
                let lacks = (running > 0).then_some("a hold that halts a running attack short of its stop");
                self.say(d, if running > 0 { "adapted" } else { "applied" }, &format!("the operations against {t} wait in Prepare; the lines hold"), Value::Null,
                    json!({"held": held, "running": running, "defend_odds": odds.map(|x| x.1)}), lacks, hour, out);
            }
            "attack" => match odds {
                None => self.say(d, "adapted", &format!("no border with {t} yet: attacks when one exists"), Value::Null, Value::Null, None, hour, out),
                Some((att, ..)) => match judge(conf, att, margin, p.weight) {
                    Verdict::Overruled(gap) => self.say(d, "overruled", &format!("attack odds {att:.2} are {gap:.2} under the line {conf:.2}: the front holds until they rise"),
                        json!({"chosen": "hold"}), json!({"prior": "attack", "attack_odds": att, "line": conf, "margin": margin, "weight": p.weight}), None, hour, out),
                    v => {
                        let why = match v {
                            Verdict::Adapted(g) => format!("attack odds {att:.2} ({g:.2} under the line): the border with {t} is the focus; operations go when ready"),
                            _ => format!("attack odds {att:.2}: the border with {t} is the focus; operations go when ready"),
                        };
                        let st = if matches!(v, Verdict::Applied) { "applied" } else { "adapted" };
                        self.say(d, st, &why, Value::Null, json!({"attack_odds": att, "line": conf}), None, hour, out);
                    }
                },
            },
            "withdraw" => {
                for &i in &mine {
                    if ops[i].phase == Phase::Prepare {
                        self.hold(&ops[i], d, format!("directive {}: posture withdraw on {t}", d.id), HOLD_ENDS);
                    }
                }
                if self.say_overruled(d, hour, out) {
                    return;
                }
                self.say(d, "cannot_express", &format!("the operations against {t} wait; no fall-back line is drawn"), Value::Null,
                    json!({"line": p.line}), Some("lines.rs: a fall-back line order for posture withdraw (the line's states)"), hour, out);
            }
            _ => {}
        }
    }

    /// `strategy.queries` answered once each: odds, landing_needs; the rest cannot_express.
    #[allow(clippy::too_many_arguments)]
    fn answer(
        &mut self,
        plan: &Value,
        w: &World,
        m: &FrontModel,
        ops: &[Operation],
        pic: &Picture,
        hour: GameHour,
        out: &mut Vec<Value>,
    ) {
        for (i, q) in plan["strategy"]["queries"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = q["id"]
                .as_str()
                .map_or_else(|| format!("query_{i}"), str::to_string);
            let key = format!("{id}|{}", q["asked"]);
            if self.answered.contains(&key) {
                continue;
            }
            self.answered.insert(key);
            out.push(answer_query(&id, q, w, m, ops, pic, hour));
        }
    }
}

/// One query's answer row ({query, ask, answer, values}; `answer` is "answered" or
/// "cannot_express: <what is lacking>"), mirrored to answers.jsonl.
pub fn answer_query(
    id: &str,
    q: &Value,
    w: &World,
    m: &FrontModel,
    ops: &[Operation],
    pic: &Picture,
    hour: GameHour,
) -> Value {
    let ask = q["ask"].as_str().unwrap_or("");
    let subj = q["subject"]
        .as_str()
        .map(str::to_string)
        .or_else(|| q["subject"].as_u64().map(|n| n.to_string()));
    let (answer, values) = match ask {
        "odds" => {
            let tags: Vec<String> = match &subj {
                Some(t) => vec![t.clone()],
                None => m
                    .fronts
                    .iter()
                    .map(|f| f.tag.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            };
            let v: Vec<Value> = tags.iter().filter_map(|t| front_odds(m, t).map(|(a, d, p, n)| json!({"front": t, "at_war": w.enemies.contains(t), "attack_odds": a, "defend_odds": d, "planning": p, "segments": n}))).collect();
            if v.is_empty() {
                (
                    "cannot_express: no border with the subject in the front model".to_string(),
                    Value::Null,
                )
            } else {
                ("answered".to_string(), json!(v))
            }
        }
        "landing_needs" => {
            let st = subj.as_deref().and_then(|s| s.parse::<u64>().ok());
            let rows = pic
                .extra_of("hoi4_invasion_gates")
                .next()
                .and_then(|b| {
                    b["orders"]
                        .as_array()
                        .or(b["invasions"].as_array())
                        .or(b.as_array())
                        .cloned()
                })
                .unwrap_or_default();
            let hit: Vec<Value> = rows
                .into_iter()
                .filter(|r| {
                    st.is_none() || r["target_state"].as_u64().or(r["state"].as_u64()) == st
                })
                .collect();
            let sea: Vec<Value> = ops
                .iter()
                .filter(|o| o.kind == Kind::Sea)
                .map(op_view)
                .collect();
            if hit.is_empty() && sea.is_empty() {
                ("cannot_express: no invasion assessment read for the subject (manage.invasion_assess absent)".to_string(), Value::Null)
            } else {
                (
                    "answered".to_string(),
                    json!({"gates": hit, "sea_operations": sea}),
                )
            }
        }
        "compare_shapes" => (
            "cannot_express: shape evaluator absent".to_string(),
            Value::Null,
        ),
        "switch_cost" => (
            "cannot_express: the production calculator is not read by the operation layer"
                .to_string(),
            Value::Null,
        ),
        other => (
            format!("cannot_express: no evaluator answers '{other}'"),
            Value::Null,
        ),
    };
    let row = json!({"query": id, "ask": ask, "subject": q["subject"], "answer": answer, "values": values,
        "day": planner_day(hour), "date": date_text(hour)});
    json!({"kind": "query_answer", "hour": hour, "chosen": row["answer"], "answer": row})
}

/// Own versus their force on each border, at war or not: divisions on each side, the odds the
/// front model computes if war began today, our fill (mean strength of the divisions on the
/// border), and whether the plan declares on it. Planned declaration targets with no border are
/// listed with `border: false`. The planner weighs waiting against going on these values.
pub fn fronts_view(w: &World, m: &FrontModel, plan: &Value) -> serde_json::Map<String, Value> {
    let declared = super::ops::declared_enemies(plan);
    let tags: BTreeSet<&String> = m.fronts.iter().map(|f| &f.tag).collect();
    let mut fronts: Vec<Value> = tags.iter().filter_map(|t| {
        let rel = m.fronts.iter().find(|f| &f.tag == *t).map(|f| format!("{:?}", f.relation));
        let segs: Vec<&super::front::Segment> = m.segments.iter().filter(|s| &&s.tag == t).collect();
        let own: Vec<usize> = segs.iter().flat_map(|s| s.own.iter().copied()).collect::<BTreeSet<_>>().into_iter().collect();
        let fill = (!own.is_empty()).then(|| own.iter().filter_map(|i| w.divs.get(*i)).map(|d| d.strength).sum::<f64>() / own.len() as f64);
        front_odds(m, t).map(|(a, d, pl, n)| json!({"enemy": t, "relation": rel, "at_war": w.enemies.contains(*t),
            "declare_planned": declared.iter().any(|x| x == *t), "attack_odds": a, "defend_odds": d, "planning": pl, "segments": n,
            "own": own.len(), "enemy_divisions": segs.iter().filter_map(|s| s.enemy_seen).sum::<f64>(),
            "enemy_expected": segs.iter().filter_map(|s| s.enemy_attack).sum::<f64>(), "fill": fill}))
    }).collect();
    for t in declared.iter().filter(|t| !tags.contains(t)) {
        fronts.push(json!({"enemy": t, "declare_planned": true, "border": false, "at_war": w.enemies.contains(t)}));
    }
    let mut p = serde_json::Map::new();
    if !fronts.is_empty() {
        p.insert("fronts".into(), json!(fronts));
    }
    p
}

/// The military picture the planner's packet reads (packet.MILITARY_SNAP names): fronts with
/// odds and planning, operations with phase, shape and value, invasions, losses and their
/// ratio, enemy surrender, enemies. Absent reads stay absent.
pub fn picture(
    w: &World,
    m: &FrontModel,
    ops: &[Operation],
    pic: &Picture,
    plan: &Value,
    hour: GameHour,
) -> Value {
    let mut p = serde_json::Map::new();
    p.extend(fronts_view(w, m, plan));
    let o: Vec<Value> = ops
        .iter()
        .filter(|o| o.kind == Kind::Land)
        .map(op_view)
        .collect();
    if !o.is_empty() {
        p.insert("operations".into(), json!(o));
    }
    let inv: Vec<Value> = ops
        .iter()
        .filter(|o| o.kind == Kind::Sea)
        .map(op_view)
        .collect();
    if !inv.is_empty() {
        p.insert("invasions".into(), json!(inv));
    }
    let me = w.player.clone().unwrap_or_default();
    let enemies: Vec<String> = w.enemies.iter().cloned().collect();
    if !enemies.is_empty() {
        p.insert("enemies".into(), json!(enemies));
        let reads = super::assess::enemy_reads(
            pic.body("wars"),
            pic.extra_of("hoi4_war_stats").next(),
            &me,
            &enemies,
        );
        let losses: BTreeMap<String, Value> = reads
            .iter()
            .filter(|r| r.cas_own.is_some() || r.cas_enemy.is_some())
            .map(|r| {
                (
                    r.tag.clone(),
                    json!({"own": r.cas_own, "enemy": r.cas_enemy}),
                )
            })
            .collect();
        let (own, en): (f64, f64) = reads.iter().fold((0.0, 0.0), |a, r| {
            (
                a.0 + r.cas_own.unwrap_or(0.0),
                a.1 + r.cas_enemy.unwrap_or(0.0),
            )
        });
        if !losses.is_empty() {
            p.insert("losses".into(), json!(losses));
            if en > 0.0 {
                p.insert("loss_ratio".into(), json!(own / en));
            }
        }
        let mut sur: BTreeMap<String, Value> = w
            .surrender
            .iter()
            .map(|(t, (s, l))| (t.clone(), json!({"progress": s, "limit": l})))
            .collect();
        for r in &reads {
            if let Some(s) = r.surrender {
                sur.entry(r.tag.clone())
                    .or_insert_with(|| json!({"progress": s}));
            }
            if r.capitulated {
                sur.insert(r.tag.clone(), json!({"progress": 1.0, "capitulated": true}));
            }
        }
        if !sur.is_empty() {
            p.insert("enemy_surrender".into(), json!(sur));
        }
    }
    // the sea theatre list, where a sea reader publishes it as an extra read
    if let Some(b) = pic.extra_of("hoi4_sea_theatres").next() {
        let by_sea = b["enemies_by_sea"].clone();
        if !by_sea.is_null() {
            p.insert("enemies_by_sea".into(), by_sea);
        }
        if !b["theatres"].is_null() {
            p.insert("theatres".into(), b["theatres"].clone());
        }
    }
    json!({"kind": "strategy_picture", "hour": hour, "picture": Value::Object(p), "day": planner_day(hour), "date": date_text(hour)})
}

/// Copy the strategist's rows of a decision record batch to RUN/planner/strategy/ (the record
/// lives in RUN/decision_record.jsonl, or RUN/full/decision_record.jsonl): acks to acks.jsonl,
/// answers to answers.jsonl, the picture to picture.json (replaced). A run without that layout
/// keeps none. THE RUN FOLDER IS THE RECORD'S OWN (9de596bb: the grandparent was taken for
/// RUN/decision_record.jsonl, so every run's acks and pictures went to one shared folder above
/// the runs and none reached its own planner).
pub fn mirror(record: &Path, rows: &[Value]) {
    let mine = |k: &'static str| rows.iter().filter(move |r| r["kind"] == k);
    let any = rows.iter().any(|r| {
        matches!(
            r["kind"].as_str(),
            Some("directive_ack" | "directive_overruled" | "query_answer" | "strategy_picture")
        )
    });
    if !any {
        return;
    }
    let Some(parent) = record.parent() else {
        return;
    };
    let run = if parent.file_name().is_some_and(|n| n == "full") {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };
    let dir = run.join("planner").join("strategy");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let append = |name: &str, lines: Vec<&Value>| {
        if lines.is_empty() {
            return;
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(name))
        {
            let mut buf = String::new();
            for l in lines {
                buf.push_str(&l.to_string());
                buf.push('\n');
            }
            let _ = f.write_all(buf.as_bytes());
        }
    };
    append(
        "acks.jsonl",
        rows.iter()
            .filter(|r| r["kind"] == "directive_ack" || r["kind"] == "directive_overruled")
            .map(|r| &r["ack"])
            .collect(),
    );
    append(
        "answers.jsonl",
        mine("query_answer").map(|r| &r["answer"]).collect(),
    );
    if let Some(p) = mine("strategy_picture").next_back() {
        let body = json!({"day": p["day"], "date": p["date"], "picture": p["picture"]});
        let tmp = dir.join("picture.json.tmp");
        if std::fs::write(&tmp, body.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("picture.json"));
        }
    }
}

#[cfg(test)]
#[path = "directives_tests.rs"]
mod tests;
