//! Resource owners (ARCHITECTURE-PLAN-1213 §3.6): one owner per slot or pool keeps it productive
//! every game day with no model call. Each owner enumerates what the game offers now (its read),
//! values every option with the dual-utility ranks of [`crate::exec_pool`] (3: a plan row names
//! it, 2: the plan's class preference, 1: the owner's own value from the read) and takes the best.
//! A plan row is a prior, never a precondition: with no row, or a row the game refuses, the slot
//! still gets the best option the game offers.
//!
//! A refused option is HELD by its dependency signature (the facts the refusal depends on, e.g.
//! the set of completed focuses, the track's offered list): it is not offered again until that
//! signature changes, so an unchanged refusal is never re-sent and the slot moves to the next
//! option at once.
//!
//! Nothing here names a country, a state, a focus, a technology or a date: every option comes
//! from the game's own enumeration, so any country and any mod is played.
//!
//! Every choice and every hold writes one decision record (CONTRACT "decision record" v1).

use crate::exec_core::{extra_key, Order, Picture};
use crate::exec_pool::{Choice, Pool};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::Path;

/// The signature of the facts a refusal depends on (stable within a run).
pub fn signature<T: Hash + ?Sized>(facts: &T) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    facts.hash(&mut h);
    h.finish()
}

/// The memory key under which an owner holds a refused option.
pub fn held_key(pool: &str, id: &str) -> String {
    format!("owner:{pool}:{id}")
}

/// Whether `id` of `pool` is held: refused while its dependency read as `sig`.
pub fn is_held(held: &HashMap<String, u64>, pool: &str, id: &str, sig: u64) -> bool {
    held.get(&held_key(pool, id)) == Some(&sig)
}

/// What an owner decided for one slot.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// send this option's order
    Take {
        choice: ChoiceOut,
        rank: u8,
        value: f64,
        why: String,
    },
    /// leave the slot this hour, for this reason (saving for a named option, short of the price)
    Hold { why: String },
}

/// A chosen option (Choice is not PartialEq; tests compare ids).
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceOut {
    pub id: String,
    pub cause: String,
    pub data: Value,
}

impl From<&Choice> for ChoiceOut {
    fn from(c: &Choice) -> Self {
        Self {
            id: c.id.clone(),
            cause: c.cause.clone(),
            data: c.data.clone(),
        }
    }
}

/// One slot's verdict with the best rejected options (for the record).
#[derive(Clone, Debug)]
pub struct SlotVerdict {
    pub slot: String,
    pub verdict: Verdict,
    pub rejected: Vec<(String, f64, String)>,
}

/// A hold whose reason starts so is a fault row (a slot the owner cannot judge), never a quiet wait.
pub const FAULT_PREFIX: &str = "fault: ";

/// The decision record of one verdict (CONTRACT "decision record" v1).
pub fn record(by: &str, hour: i64, sv: &SlotVerdict, tool: &str, refs: Value) -> Value {
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let rejected: Vec<Value> = sv
        .rejected
        .iter()
        .take(3)
        .map(|(id, v, why)| json!({"id": id, "value": v, "why": why}))
        .collect();
    let (kind, chose, why) = match &sv.verdict {
        Verdict::Take {
            choice,
            rank,
            value,
            why,
        } => (
            "choose",
            json!({"id": choice.id, "order": tool, "objects": [sv.slot], "value": value,
                   "rank": rank, "order_id": format!("{by}:{}", choice.id)}),
            why.clone(),
        ),
        Verdict::Hold { why } if why.starts_with(FAULT_PREFIX) => {
            ("fault", Value::Null, why.clone())
        }
        Verdict::Hold { why } => ("hold", Value::Null, why.clone()),
    };
    json!({"v": 1, "hour": hour, "unix_ms": unix_ms, "picture": 0, "by": format!("pool:{by}"),
           "kind": kind, "chose": chose, "why": why, "rejected": rejected,
           "assumptions": [], "facts": {}, "rule": null, "refs": refs})
}

/// Append records to RUN/decision_record.jsonl (the executor's decision record) (append-only; a run without a folder keeps none).
pub fn append_records(dir: Option<&Path>, records: &[Value]) {
    // every lane's answer reaches the alert ledger, with a run folder or without
    crate::alert_ledger::tap(records);
    let Some(dir) = dir else { return };
    if records.is_empty() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("decision_record.jsonl"))
    {
        // ONE WRITE PER BATCH (a war bed's record held five rows torn by another writer's row
        // inside them: `writeln!` on a File writes in pieces, and appends of two writers
        // interleave between the pieces; a single append of whole lines does not)
        let mut text = String::new();
        for r in records {
            text.push_str(&r.to_string());
            text.push('\n');
        }
        let _ = f.write_all(text.as_bytes());
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[][..], Vec::as_slice)
}

/// Sort scored choices best first: rank, then value, then id (stable and total).
/// Rank, then value, then the choice's own tie-break (`data.tie`, lower first: a price, a
/// duration; used only when the values are equal), then id (stable and total).
fn best_first(scored: &mut [((u8, f64), Choice)]) {
    let tie = |c: &Choice| c.data["tie"].as_f64().unwrap_or(0.0);
    scored.sort_by(|a, b| {
        b.0 .0
            .cmp(&a.0 .0)
            .then(b.0 .1.total_cmp(&a.0 .1))
            .then(tie(&a.1).total_cmp(&tie(&b.1)))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
}

// ------------------------------------------------------------------------------------------------
// Targets (CONTRACT "targets and weights for the pool owners")

/// One target of the plan's route: what must hold by when, and its stake.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: String,
    pub kind: String,
    pub weight: f64,
    /// game hour of `expect` (None: no date)
    pub expect: Option<i64>,
    /// the focuses its `by_condition` names (the focus whose completion or availability makes
    /// the target due): what a focus unlocks toward it
    pub focuses: Vec<String>,
}

fn focus_atoms(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(t) => {
            for atom in t.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',') {
                for prefix in ["focus_completed:", "focus_available:"] {
                    if let Some(key) = atom.strip_prefix(prefix) {
                        if !key.is_empty() && !out.iter().any(|k| k == key) {
                            out.push(key.to_string());
                        }
                    }
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| focus_atoms(x, out)),
        Value::Object(m) => m.values().for_each(|x| focus_atoms(x, out)),
        _ => {}
    }
}

/// The plan's targets (`targets`, else the route's `_targets`), weight 0 (gate-only) left out.
pub fn targets(plan: &Value) -> Vec<Target> {
    let list = if plan["targets"].is_array() {
        &plan["targets"]
    } else {
        &plan["_targets"]
    };
    arr(list)
        .iter()
        .filter_map(|t| {
            let weight = t["weight"].as_f64().filter(|w| w.is_finite() && *w > 0.0)?;
            let mut focuses = Vec::new();
            focus_atoms(&t["by_condition"], &mut focuses);
            Some(Target {
                id: s(&t["id"]).to_string(),
                kind: s(&t["kind"]).to_string(),
                weight,
                expect: t["expect"]
                    .as_str()
                    .and_then(crate::plan_predicate::date_hour),
                focuses,
            })
        })
        .collect()
}

/// urgency(t) = 1 / max(1, days from now to t.expect / 30) (a target past due is most urgent).
pub fn urgency(t: &Target, now: i64) -> f64 {
    match t.expect {
        Some(at) if now > 0 => 1.0 / (((at - now) as f64 / 24.0 / 30.0).max(1.0)),
        _ => 1.0,
    }
}

/// How a doctrine's modifiers are summed (said in every record that uses it).
pub const DOCTRINE_SCALE: &str = "every modifier point weighs the same unless the plan's value.doctrine_weights names it; rewards count half, a cost or penalty counts negative";

/// A doctrine option's strength from the modifiers the doctrines read gives (its script): the
/// sum of its modifiers, a key the plan weighs (`value.doctrine_weights`, key or key prefix ->
/// weight) by that weight, a cost, penalty, attrition, loss or consumption key with its sign
/// turned (lower is better), and its mastery rewards at half (they come later). None when the
/// read carries no modifiers (an older server).
pub fn doctrine_strength(data: &Value, plan: &Value) -> Option<f64> {
    let (m, r) = (
        data["modifiers"].as_object(),
        data["reward_modifiers"].as_object(),
    );
    if m.is_none() && r.is_none() {
        return None;
    }
    let weights = plan["value"]["doctrine_weights"].as_object();
    let sum =
        |o: Option<&serde_json::Map<String, Value>>| o.map_or(0.0, |o| modifier_points(o, weights));
    Some(sum(m) + 0.5 * sum(r))
}

/// The best doctrine a folder offers by value per experience point (`(id, value per point,
/// cost)`), on the scale the officer corps spirits are valued on: the stake of the unmet targets
/// the folder's experience serves (1 without one) times the option's strength, over its price.
/// None when the read carries no option with modifiers and a price.
pub fn best_doctrine_per_xp(
    read: &Value,
    folder_kind: &str,
    plan: &Value,
    hour: i64,
) -> Option<(String, f64, f64)> {
    let held = std::collections::HashMap::new();
    let d = Doctrines {
        held: &held,
        reserve: Default::default(),
        rows: Default::default(),
        preferred: Default::default(),
    };
    let pic = picture_with(hour, &[(doctrines_read(), read.clone())]);
    let mut best: Option<(String, f64, f64)> = None;
    for c in Pool::options(&d, &pic) {
        let folder = s(&c.data["folder"]);
        if xp_kind(folder) != folder_kind {
            continue;
        }
        let (Some(strength), Some(cost)) = (
            doctrine_strength(&c.data, plan),
            c.data["cost"].as_f64().filter(|c| *c > 0.0),
        ) else {
            continue;
        };
        let stake: f64 = targets(plan)
            .iter()
            .filter(|t| folder_serves(folder, &t.kind))
            .map(|t| t.weight * urgency(t, hour))
            .sum();
        let per = if stake > 0.0 { stake } else { 1.0 } * strength / cost;
        if best.as_ref().is_none_or(|b| per > b.1) {
            best = Some((c.id.clone(), per, cost));
        }
    }
    best
}

/// The points of a modifier map: each modifier's number, weighed by `weights` (key or key
/// prefix -> weight, longest prefix wins; 1 by default), a cost, penalty, attrition, loss or
/// consumption key with its sign turned (lower is better).
pub fn modifier_points(
    m: &serde_json::Map<String, Value>,
    weights: Option<&serde_json::Map<String, Value>>,
) -> f64 {
    m.iter()
        .filter_map(|(k, v)| {
            let v = v.as_f64()?;
            let lower_better = ["cost", "penalty", "attrition", "loss", "consumption"]
                .iter()
                .any(|w| k.contains(w));
            let w = weights
                .and_then(|ws| {
                    ws.iter()
                        .filter(|(p, _)| k.starts_with(p.as_str()))
                        .max_by_key(|(p, _)| p.len())
                        .and_then(|(_, w)| w.as_f64())
                })
                .unwrap_or(1.0);
            Some(w * if lower_better { -v } else { v })
        })
        .sum()
}

/// How a technology's value is reckoned (said in every record that uses it).
pub const TECH_SCALE: &str = "its effects' points (equal weight per point unless the plan's value.tech_weights names them; a cost or penalty counts negative) plus one per unlocked equipment, unit or building, per day of research cost, times the stake of the plan's unmet targets; plus weight x urgency / steps for a research target it leads to";

/// The value of starting `tech` now, from the technology read's `details` and `toward` (None:
/// the read carries no details, an older server) with why.
pub fn tech_value(tech: &str, read: &Value, plan: &Value, now: i64) -> Option<(f64, String)> {
    let d = read["details"].get(tech)?;
    let weights = plan["value"]["tech_weights"].as_object();
    let strength = d["effects"]
        .as_object()
        .map_or(0.0, |m| modifier_points(m, weights))
        + arr(&d["enables"]).len() as f64;
    let cost = d["research_cost"]
        .as_f64()
        .filter(|c| *c > 0.0)
        .unwrap_or(1.0);
    let ts = targets(plan);
    let stake: f64 = ts.iter().map(|t| t.weight * urgency(t, now)).sum();
    let mut toward = 0.0;
    let mut names = Vec::new();
    for t in ts.iter().filter(|t| t.kind == "research.tech") {
        let Some(goal) = plan_target(plan, &t.id)["need"]["tech"].as_str() else {
            continue;
        };
        let path = arr(&read["toward"][goal]);
        if path.iter().any(|p| s(p) == tech) {
            let v = t.weight * urgency(t, now) / path.len().max(1) as f64;
            toward += v;
            names.push(format!("{} ({v:.3})", t.id));
        }
    }
    let general = strength / cost * if stake > 0.0 { stake } else { 1.0 };
    let why = if names.is_empty() {
        format!("strength {strength:.2} per research cost {cost:.2}")
    } else {
        format!(
            "leads to {}; strength {strength:.2} per research cost {cost:.2}",
            names.join(", ")
        )
    };
    Some((toward + general, why))
}

/// The research.tech goals of the plan's targets (asked of the read as `toward`).
pub fn tech_goals(plan: &Value) -> Vec<String> {
    let list = if plan["targets"].is_array() {
        &plan["targets"]
    } else {
        &plan["_targets"]
    };
    arr(list)
        .iter()
        .filter(|t| s(&t["kind"]) == "research.tech")
        .filter_map(|t| t["need"]["tech"].as_str().map(str::to_string))
        .take(32)
        .collect()
}

fn plan_target<'a>(plan: &'a Value, id: &str) -> &'a Value {
    let list = if plan["targets"].is_array() {
        &plan["targets"]
    } else {
        &plan["_targets"]
    };
    arr(list)
        .iter()
        .find(|t| s(&t["id"]) == id)
        .unwrap_or(&Value::Null)
}

/// The target kinds a doctrine folder's experience serves.
pub fn folder_serves(folder: &str, kind: &str) -> bool {
    match xp_kind(folder) {
        "air" => kind.starts_with("force.air"),
        "navy" => kind.starts_with("force.navy"),
        _ => kind.starts_with("force.land") || kind.starts_with("force.hold"),
    }
}

// ------------------------------------------------------------------------------------------------
// Experience: doctrines (army, navy, air)

/// The doctrines read the owner decides on (an extra read of the picture).
pub fn doctrines_read() -> (&'static str, Value) {
    ("hoi4_doctrines", json!({"include_catalog": true}))
}

/// The experience pool of a doctrine folder.
pub fn xp_kind(folder: &str) -> &'static str {
    match folder {
        "air" => "air",
        "naval" | "navy" => "navy",
        _ => "army",
    }
}

/// Experience spent on doctrines: every folder without a grand doctrine takes one, every empty
/// track takes a subdoctrine, as soon as the folder's experience above its reserve pays.
pub struct Doctrines<'a> {
    /// refused options held by signature
    pub held: &'a HashMap<String, u64>,
    /// experience kept back per pool ("army", "navy", "air"): what the plan's budget holds for
    /// templates, designs and its own rows
    pub reserve: BTreeMap<String, f64>,
    /// ids the plan's pending doctrine rows name (rank 3)
    pub rows: BTreeSet<String>,
    /// the plan's preference per folder, best first (doctrine_defaults, then the evaluators'
    /// ranking): rank 2
    pub preferred: BTreeMap<String, Vec<String>>,
}

impl Doctrines<'_> {
    fn price(o: &Value) -> f64 {
        o["estimated_cost_after_reduction"]
            .as_f64()
            .or_else(|| o["xp_cost"].as_f64())
            .unwrap_or(f64::INFINITY)
    }

    /// The experience a folder holds.
    pub fn experience(read: &Value, folder: &Value) -> f64 {
        folder["experience"]
            .as_f64()
            .or_else(|| read["experience"][xp_kind(s(&folder["folder"]))]["value"].as_f64())
            .unwrap_or(0.0)
    }

    /// One verdict per slot that has an option: (folder, grand) or (folder, track).
    pub fn verdicts(&self, pic: &Picture, plan: &Value) -> Vec<SlotVerdict> {
        let (tool, args) = doctrines_read();
        let Some(read) = pic.extra(tool, &args) else {
            return Vec::new();
        };
        let options = self.options(pic);
        let mut out = Vec::new();
        // one slot of a folder at a time: the experience is shared, the next is judged after
        for folder in arr(&read["folders"]) {
            let name = s(&folder["folder"]);
            if name.is_empty() {
                continue;
            }
            let xp = Self::experience(read, folder);
            let reserve = self.reserve.get(xp_kind(name)).copied().unwrap_or(0.0);
            let mut scored: Vec<((u8, f64), Choice)> = options
                .iter()
                .filter(|c| s(&c.data["folder"]) == name)
                .map(|c| (self.value(c, pic, plan), c.clone()))
                .filter(|((_, v), _)| v.is_finite())
                .collect();
            if scored.is_empty() {
                // never a silent skip: every folder says why it takes nothing this day
                let open = folder["grand_doctrine"].is_null()
                    || arr(&folder["tracks"])
                        .iter()
                        .any(|t| !s(&t["track"]).is_empty() && t["subdoctrine"].is_null());
                let offered = options
                    .iter()
                    .filter(|c| s(&c.data["folder"]) == name)
                    .count();
                let why = if !open {
                    format!("{name}: every slot holds a doctrine ({xp:.0} experience)")
                } else if offered > 0 {
                    format!("{FAULT_PREFIX}{name}: {offered} options offered and none has a price the read gives ({xp:.0} experience): the folder cannot be scored")
                } else {
                    format!("{FAULT_PREFIX}{name}: an empty slot and no option offered that is not held after a refusal ({xp:.0} experience): the doctrines read or the held refusals keep the folder shut")
                };
                out.push(SlotVerdict {
                    slot: format!("slot:doctrine:{name}"),
                    verdict: Verdict::Hold { why },
                    rejected: Vec::new(),
                });
                continue;
            }
            best_first(&mut scored);
            // the best rank present decides (a named option is never passed over for an unnamed
            // one); inside it the best option the experience pays for, else the folder waits
            // for the best of that rank (saving for it)
            let top = scored[0].0 .0;
            let served: Vec<String> = targets(plan)
                .iter()
                .filter(|t| folder_serves(name, &t.kind))
                .map(|t| {
                    format!(
                        "{} (weight {:.3}, urgency {:.2})",
                        t.id,
                        t.weight,
                        urgency(t, pic.hour)
                    )
                })
                .collect();
            let strength = doctrine_strength(&scored[0].1.data, plan);
            let source = match (top, strength) {
                (3, _) => "a plan row".to_string(),
                (2, _) => "the plan's preference for the folder".to_string(),
                (_, Some(st)) if served.is_empty() => format!("no plan row, no target this experience serves; valued by its own modifiers (strength {st:.3}, {DOCTRINE_SCALE})"),
                (_, Some(st)) => format!("no plan row; serves {}; valued by its modifiers (strength {st:.3}, {DOCTRINE_SCALE})", served.join(", ")),
                (_, None) if served.is_empty() => "no plan row, no target this experience serves; no valuation: cheapest".to_string(),
                (_, None) => format!("no plan row; serves {}; no valuation per option: cheapest", served.join(", ")),
            };
            let pays =
                |c: &Choice| xp - reserve >= c.data["cost"].as_f64().unwrap_or(f64::INFINITY);
            let taken = scored.iter().find(|((r, _), c)| *r == top && pays(c));
            let rejected: Vec<(String, f64, String)> = scored
                .iter()
                .filter(|(_, c)| taken.is_none_or(|(_, t)| t.id != c.id))
                .map(|((r, v), c)| {
                    let why = if pays(c) {
                        "lower value"
                    } else {
                        "costs more than the experience above the reserve"
                    };
                    (c.id.clone(), *r as f64 * 1e6 + v, why.to_string())
                })
                .collect();
            let (verdict, slot) = match taken {
                Some(((rank, value), c)) => {
                    let cost = c.data["cost"].as_f64().unwrap_or(0.0);
                    (
                        Verdict::Take {
                            choice: c.into(),
                            rank: *rank,
                            value: *value,
                            why: format!("{name}: {} for {cost:.0} of {xp:.0} experience ({reserve:.0} kept back); {source}", c.id),
                        },
                        s(&c.data["slot"]).to_string(),
                    )
                }
                None => {
                    let best = &scored[0].1;
                    let cost = best.data["cost"].as_f64().unwrap_or(0.0);
                    (
                        Verdict::Hold {
                            why: format!("{name}: waits for experience: {} ({source}) costs {cost:.0}, {xp:.0} held, {reserve:.0} kept back", best.id),
                        },
                        s(&best.data["slot"]).to_string(),
                    )
                }
            };
            out.push(SlotVerdict {
                slot,
                verdict,
                rejected,
            });
        }
        out
    }

    /// The signature a refusal of this option depends on: the folder's grand doctrine, the
    /// options its slot offers and the price. Experience is not in it (a price above the
    /// experience is never sent).
    pub fn dependency(c: &Choice) -> u64 {
        signature(&(
            s(&c.data["grand"]).to_string(),
            c.data["offered"].to_string(),
            c.data["cost"].to_string(),
        ))
    }
}

impl Pool for Doctrines<'_> {
    fn name(&self) -> &'static str {
        "doctrines"
    }
    fn free(&self, pic: &Picture) -> u32 {
        let mut slots: BTreeSet<String> = BTreeSet::new();
        for c in self.options(pic) {
            slots.insert(s(&c.data["slot"]).to_string());
        }
        slots.len() as u32
    }
    fn options(&self, pic: &Picture) -> Vec<Choice> {
        let (tool, args) = doctrines_read();
        let Some(read) = pic.extra(tool, &args) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for folder in arr(&read["folders"]) {
            let name = s(&folder["folder"]);
            if name.is_empty() {
                continue;
            }
            let grand_id = folder["grand_doctrine"]
                .as_str()
                .or_else(|| folder["grand_doctrine"]["id"].as_str())
                .unwrap_or("");
            let mut push = |id: &str, track: Option<&str>, o: &Value, offered: &[Value]| {
                let offered: Vec<&str> = offered.iter().map(|o| s(&o["id"])).collect();
                let slot = match track {
                    Some(t) => format!("slot:doctrine:{name}:{t}"),
                    None => format!("slot:doctrine:{name}:grand"),
                };
                let c = Choice {
                    id: id.to_string(),
                    cause: format!("{slot}:{id}"),
                    data: json!({"folder": name, "track": track, "slot": slot,
                                 "cost": Self::price(o), "tie": Self::price(o), "grand": grand_id,
                                 "modifiers": o["modifiers"], "reward_modifiers": o["reward_modifiers"],
                                 "offered": offered}),
                };
                if !is_held(self.held, "doctrines", id, Self::dependency(&c)) {
                    out.push(c);
                }
            };
            if folder["grand_doctrine"].is_null() {
                let offered = arr(&folder["available_grand_doctrines"]);
                for o in offered {
                    push(s(&o["id"]), None, o, offered);
                }
                continue;
            }
            for track in arr(&folder["tracks"]) {
                let t = s(&track["track"]);
                if t.is_empty() || !track["subdoctrine"].is_null() {
                    continue;
                }
                let offered: Vec<Value> = arr(&track["available_subdoctrines"])
                    .iter()
                    .filter(|o| o["already_chosen_elsewhere"] != json!(true))
                    .cloned()
                    .collect();
                for o in &offered {
                    push(s(&o["id"]), Some(t), o, &offered);
                }
            }
        }
        out.retain(|c| !c.id.is_empty());
        out
    }
    fn value(&self, c: &Choice, pic: &Picture, plan: &Value) -> (u8, f64) {
        let cost = c.data["cost"].as_f64().unwrap_or(f64::INFINITY);
        if !cost.is_finite() {
            return (1, f64::NAN);
        }
        if self.rows.contains(&c.id) {
            return (3, -cost);
        }
        if let Some(at) = self
            .preferred
            .get(s(&c.data["folder"]))
            .and_then(|p| p.iter().position(|id| id == &c.id))
        {
            return (2, -(at as f64));
        }
        // the folder's share of the unmet targets its experience serves; the doctrines read
        // carries no effects per option, so inside a folder the price breaks the tie
        let folder = s(&c.data["folder"]);
        let v: f64 = targets(plan)
            .iter()
            .filter(|t| folder_serves(folder, &t.kind))
            .map(|t| t.weight * urgency(t, pic.hour))
            .sum();
        match doctrine_strength(&c.data, plan) {
            Some(strength) if v > 0.0 => (1, v * strength),
            Some(strength) => (1, strength),
            None => (1, v),
        }
    }
    fn order(&self, c: &Choice, _pic: &Picture) -> Order {
        let args = match c.data["track"].as_str() {
            Some(t) => json!({"doctrine": c.id, "track": t}),
            None => json!({"doctrine": c.id}),
        };
        let mut o = Order::new(
            "owners",
            format!("doctrine:{}", c.id),
            "hoi4_doctrine_adopt",
            args,
        );
        o.objects = vec![s(&c.data["slot"]).to_string()];
        o.cause = c.cause.clone();
        o
    }
}

// ------------------------------------------------------------------------------------------------
// National focus

/// The extra-read key under which the focus owner finds the files' verdicts of every focus of
/// the loaded tree not yet completed (hoi4_focus_available rows, gathered by the caller from
/// hoi4_focus_list pages in chunks the tool takes).
pub fn focus_rows_key() -> (&'static str, Value) {
    ("hoi4_focus_available", json!({"focuses": "tree"}))
}

/// The extra-read key of the files' rows of the focuses the targets name (their `chain` and
/// `serving`: what leads to each).
pub fn focus_target_rows_key() -> (&'static str, Value) {
    ("hoi4_focus_available", json!({"focuses": "targets"}))
}

/// The focuses the plan's targets name, not completed (the caller asks the files about them).
pub fn target_focuses(plan: &Value, completed: &BTreeSet<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in targets(plan) {
        for f in t.focuses {
            if !completed.contains(&f) && !out.contains(&f) {
                out.push(f);
            }
        }
    }
    out.truncate(32);
    out
}

/// The national focus slot: never empty while the tree offers a focus.
pub struct Focus<'a> {
    pub held: &'a HashMap<String, u64>,
    /// the completed focuses (the dependency of every focus refusal)
    pub completed: &'a BTreeSet<String>,
    /// the plan's path and fallback keys (rank 3)
    pub rows: BTreeSet<String>,
    /// why a key may not fill the slot now (a deadline chain's slack, the plan's harmless list,
    /// a window): None = it may
    pub filler: &'a dyn Fn(&str, Option<f64>) -> Option<String>,
}

impl Focus<'_> {
    /// What this focus unlocks toward each unmet target: weight x urgency / the focuses its
    /// chain still needs, for every target whose focus it is or serves (the files' `serving`).
    pub fn contribution(&self, c: &Choice, pic: &Picture, plan: &Value) -> Vec<(String, f64)> {
        let (tool, args) = focus_target_rows_key();
        let rows = pic.extra(tool, &args);
        let mut out = Vec::new();
        for t in targets(plan) {
            let mut best = 0.0f64;
            for x in &t.focuses {
                if self.completed.contains(x) {
                    continue;
                }
                let row =
                    rows.and_then(|r| arr(&r["focuses"]).iter().find(|r| s(&r["focus"]) == x));
                let serves = x == &c.id
                    || row.is_some_and(|r| arr(&r["serving"]).iter().any(|k| s(k) == c.id));
                if serves {
                    let steps = row.map_or(1, |r| arr(&r["chain"]).len().max(1)) as f64;
                    best = best.max(t.weight * urgency(&t, pic.hour) / steps);
                }
            }
            if best > 0.0 {
                out.push((t.id.clone(), best));
            }
        }
        out
    }

    /// The signature a focus refusal depends on: what is completed.
    pub fn dependency(completed: &BTreeSet<String>) -> u64 {
        signature(completed)
    }

    /// The verdict for the focus slot (None: the tree offers nothing).
    pub fn verdict(&self, pic: &Picture, plan: &Value) -> Option<SlotVerdict> {
        let (tool, args) = focus_rows_key();
        let rows = pic.extra(tool, &args)?;
        let mut rejected: Vec<(String, f64, String)> = Vec::new();
        let mut scored: Vec<((u8, f64), Choice)> = Vec::new();
        for c in self.options(pic) {
            let days = c.data["days"].as_f64();
            if let Some(why) = (self.filler)(&c.id, days) {
                rejected.push((c.id.clone(), 0.0, why));
                continue;
            }
            let v = self.value(&c, pic, plan);
            if v.1.is_finite() {
                scored.push((v, c));
            }
        }
        if scored.is_empty() {
            let offered = arr(&rows["focuses"]).len();
            return (offered > 0 || !rejected.is_empty()).then(|| SlotVerdict {
                slot: "slot:focus".into(),
                verdict: Verdict::Hold {
                    why: if rejected.is_empty() {
                        format!("no focus of the {offered} not completed can start now (the files say unavailable, or each is held after a refusal until a focus completes)")
                    } else {
                        format!("every startable focus waits: {}", rejected[0].2)
                    },
                },
                rejected,
            });
        }
        best_first(&mut scored);
        let ((rank, value), best) = scored[0].clone();
        let toward = self.contribution(&best, pic, plan);
        let valued = if toward.is_empty() {
            "no valuation: the shortest focus the game surely lets start".to_string()
        } else {
            let mut t = toward.clone();
            t.sort_by(|a, b| b.1.total_cmp(&a.1));
            format!(
                "unlocks toward {}",
                t.iter()
                    .map(|(id, v)| format!("{id} ({v:.3})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let source = match rank {
            3 => format!("the plan's path; {valued}"),
            2 => format!("marked harmless by the plan; {valued}"),
            _ => format!("no plan row; {valued}"),
        };
        let days = best.data["days"]
            .as_f64()
            .map_or(String::new(), |d| format!(" ({d:.0} days)"));
        let mut rej: Vec<(String, f64, String)> = scored[1..]
            .iter()
            .map(|((r, v), c)| (c.id.clone(), *r as f64 * 1e6 + v, "lower value".to_string()))
            .collect();
        rej.extend(rejected);
        Some(SlotVerdict {
            slot: "slot:focus".into(),
            verdict: Verdict::Take {
                choice: (&best).into(),
                rank,
                value,
                why: format!("{}{days}: {source}", best.id),
            },
            rejected: rej,
        })
    }
}

impl Pool for Focus<'_> {
    fn name(&self) -> &'static str {
        "focus"
    }
    fn free(&self, _pic: &Picture) -> u32 {
        1
    }
    fn options(&self, pic: &Picture) -> Vec<Choice> {
        let (tool, args) = focus_rows_key();
        let Some(rows) = pic.extra(tool, &args) else {
            return Vec::new();
        };
        let sig = Self::dependency(self.completed);
        arr(&rows["focuses"])
            .iter()
            .filter_map(|row| {
                let id = s(&row["focus"]);
                if id.is_empty() || self.completed.contains(id) || row["bypass"] == json!(true) {
                    return None;
                }
                // the game's own answer when the module serves it, else the files' verdict
                let can = match row["game"]["can_start"].as_bool() {
                    Some(b) => b,
                    None => s(&row["state"]) != "unavailable",
                };
                if !can || is_held(self.held, "focus", id, sig) {
                    return None;
                }
                let certain =
                    row["game"]["can_start"] == json!(true) || s(&row["state"]) == "available";
                // tie-break only: a start the files are sure of, then the shorter focus
                let tie = if certain { 0.0 } else { 1e4 } + row["days"].as_f64().unwrap_or(70.0);
                Some(Choice {
                    id: id.to_string(),
                    cause: format!("slot:focus:{id}@{sig:x}"),
                    data: json!({"days": row["days"], "certain": certain, "tie": tie}),
                })
            })
            .collect()
    }
    fn value(&self, c: &Choice, pic: &Picture, plan: &Value) -> (u8, f64) {
        let v = self
            .contribution(c, pic, plan)
            .iter()
            .map(|(_, v)| v)
            .sum::<f64>();
        if self.rows.contains(&c.id) {
            return (3, v);
        }
        if plan["focus_harmless"]
            .as_array()
            .is_some_and(|h| h.iter().any(|k| k.as_str() == Some(c.id.as_str())))
        {
            return (2, v);
        }
        (1, v)
    }
    fn order(&self, c: &Choice, _pic: &Picture) -> Order {
        let mut o = Order::new(
            "owners",
            format!("focus:{}", c.id),
            "hoi4_focus_start",
            json!({"focus": c.id}),
        );
        o.objects = vec!["slot:focus".into()];
        o.cause = c.cause.clone();
        o
    }
}

// ------------------------------------------------------------------------------------------------
// Construction

/// The construction queue's default jobs when the plan lists none (the queue is never left
/// idle): civilian factories while the nearest unmet force or stock target (the weightiest of
/// the earliest) lies further away than a civilian factory takes to pay for itself in military
/// factories (build it, then build with it: 2 x its build days plus a military factory's), else
/// military factories. At war with civilian factories dropped, military factories. Build days =
/// cost / (factories a project takes x output per factory), with the game's base values unless
/// the plan names them (`construction_costs`: industrial_complex, arms_factory, per_factory,
/// max_factories). Returns (jobs in the plan's `construction` shape, why).
pub fn construction_default(plan: &Value, now: i64, civs_dropped: bool) -> (Vec<Value>, String) {
    let c = &plan["construction_costs"];
    let n = |k: &str, d: f64| {
        c[k].as_f64()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(d)
    };
    let rate = n("per_factory", 5.0) * n("max_factories", 15.0);
    let civ_days = n("industrial_complex", 10800.0) / rate;
    let mil_days = n("arms_factory", 7200.0) / rate;
    let pays_after = 2.0 * civ_days + mil_days;
    let job =
        |b: &str| json!({"building": b, "count": 2, "states": [], "fallback_any_own_state": true});
    // a dated force.navy target (naval dominance for a crossing, transports and escorts) is
    // served by dockyards when a dockyard built now still delivers ships before its date: the
    // dockyard's build days plus one ship's build days (`ship_days`, default 120) fit before
    // `expect`. Its stake (weight x urgency) is weighed against the nearest land or air target's;
    // the larger stake's building comes first, the other second.
    let dock_days = n("dockyard", 6500.0) / rate;
    let ship_days = n("ship_days", 120.0);
    let stake_of = |navy: bool| -> Option<(f64, f64, Target)> {
        targets(plan)
            .into_iter()
            .filter(|t| (t.kind.starts_with("force.navy")) == navy)
            .filter(|t| t.kind.starts_with("force.") || t.kind.starts_with("stock."))
            .filter_map(|t| {
                let at = t.expect?;
                let days = (at - now) as f64 / 24.0;
                // a dockyard's ships come a dockyard and a ship later: a naval target is as
                // urgent as its date less that lead
                let lead = if navy {
                    (dock_days + ship_days) * 24.0
                } else {
                    0.0
                };
                Some((t.weight * urgency(&t, now + lead as i64), days, t))
            })
            .filter(|(_, days, _)| !navy || *days >= dock_days + ship_days)
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    if let Some((navy_stake, days, t)) = stake_of(true) {
        let other = stake_of(false).map_or(0.0, |o| o.0);
        let (mut jobs, base_why) = factory_default(plan, now, civs_dropped, pays_after, &job);
        if navy_stake >= other {
            jobs.insert(0, job("dockyard"));
        } else {
            jobs.push(job("dockyard"));
        }
        return (
            jobs,
            format!(
                "no construction row; {} (naval, stake {navy_stake:.3} against {other:.3} for land and air) is due in {days:.0} days, after the {:.0} days a dockyard takes plus {ship_days:.0} for a ship: dockyards {}; how many ships the crossing still lacks is not read (no sea balance read); besides: {}",
                t.id,
                dock_days,
                if navy_stake >= other { "first" } else { "second" },
                base_why.trim_start_matches("no construction row; ")
            ),
        );
    }
    factory_default(plan, now, civs_dropped, pays_after, &job)
}

/// Whether a construction row's `building` waits behind the default judgment's first building
/// (`default_first`): a civilian factory row while the judgment puts military factories first
/// (a civilian factory no longer pays back before the plan's targets). Pure.
pub fn pays_back_too_late(default_first: Option<&Value>, building: &str) -> bool {
    building == "industrial_complex" && default_first.is_some_and(|b| b == "arms_factory")
}

/// Civilian or military factories (see [`construction_default`]).
fn factory_default(
    plan: &Value,
    now: i64,
    civs_dropped: bool,
    pays_after: f64,
    job: &dyn Fn(&str) -> Value,
) -> (Vec<Value>, String) {
    let nearest = targets(plan)
        .into_iter()
        .filter(|t| !t.kind.starts_with("force.navy"))
        .filter(|t| t.kind.starts_with("force.") || t.kind.starts_with("stock."))
        .filter_map(|t| t.expect.map(|at| ((at - now) as f64 / 24.0, t)))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(b.1.weight.total_cmp(&a.1.weight)));
    if civs_dropped {
        return (
            vec![job("arms_factory")],
            "no construction row; at war civilian factories are dropped: military factories".into(),
        );
    }
    match nearest {
        Some((days, t)) if days <= pays_after => (
            vec![job("arms_factory")],
            format!("no construction row; {} is due in {days:.0} days, under the {pays_after:.0} days a civilian factory needs to pay back: military factories", t.id),
        ),
        Some((days, t)) => (
            vec![job("industrial_complex")],
            format!("no construction row; {} is due in {days:.0} days, past the {pays_after:.0} days a civilian factory needs to pay back: civilian factories", t.id),
        ),
        None => (
            vec![job("industrial_complex")],
            "no construction row and no dated force target: civilian factories (they compound)".into(),
        ),
    }
}

/// A picture carrying one extra read (the adapters' bridge from today's step functions).
pub fn picture_with(hour: i64, reads: &[((&str, Value), Value)]) -> Picture {
    let mut pic = Picture {
        hour,
        ..Picture::default()
    };
    for ((tool, args), body) in reads {
        pic.extra
            .insert(extra_key(tool, args), std::sync::Arc::new(body.clone()));
    }
    pic
}

#[cfg(test)]
#[path = "owners_tests.rs"]
mod tests;
