//! The monitor's acted-on facts, computed by the runtime from its own picture every step. This
//! ports the Python monitor (`hoi4_live/observe`'s port notes; source of truth
//! `hoi4_live/observe/idle_rows.py`, `relevance.py`, `issue_rules.py`) so the runtime computes the
//! facts it acts on instead of reading them back from the monitor's files:
//! - §1 idle facts ([`idle_facts`]) and their spells ([`IdleRows`]): one row per fact, `idle`
//!   true, false or null (unread), and an unread part never starts, extends or ends a spell;
//! - §2 relevance ([`moot_cause`], [`regime`]): whether an issue still has a subject;
//! - §3 the rule table ([`rule_for`]): class, lane, deadlines and the reason of each deadline;
//! - §5 issues_open.json staleness ([`staleness`], [`IssuesWatch`]).
//!
//! The tables (idle facts, WAR_ONLY, REGIME_BOUND, SUBJECT_KIND, the issue and alert rules) are the
//! monitor's own export (`exec_monitor_rules.json`); the worked cases (`exec_monitor_cases.json`)
//! are the Python outputs the tests compare against. Nothing here names a country, state or date.

use crate::plan_run::GameHour;
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// About one adviser or law: political power beyond the planned need by this much is idle.
pub const PP_STEP: f64 = 150.0;
/// The game's political power cap: power there is lost every day.
pub const PP_CAP: f64 = 2000.0;
/// The experience level judged idle when no doctrine folder shows a cheaper buy.
pub const XP_STEP: f64 = 100.0;

const CODE_PREFIX: &str = "idle:";
/// Days before each month on the game's 365-day calendar.
const CUM: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

/// The monitor's rule tables (rules.json of the port), parsed once.
pub fn rules() -> &'static Value {
    static RULES: OnceLock<Value> = OnceLock::new();
    RULES.get_or_init(|| {
        serde_json::from_str(include_str!("exec_monitor_rules.json")).unwrap_or_default()
    })
}

// ---- small readers (Python truthiness and str()) ----

/// The value at `path`, None when absent or null (Python's `_g`).
fn get<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(v, |d, p| d.get(*p))
        .filter(|x| !x.is_null())
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python's `str()` of a JSON value.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => (if *b { "True" } else { "False" }).into(),
        other => other.to_string(),
    }
}

fn py_opt(v: Option<&Value>) -> String {
    v.map_or_else(|| "None".into(), py_str)
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn named(list: &[String]) -> String {
    if list.is_empty() {
        String::new()
    } else {
        format!(" ({})", list[..list.len().min(3)].join(", "))
    }
}

fn row(
    fact: &str,
    idle: Option<bool>,
    text: String,
    amount: Value,
    subject: Option<String>,
) -> Value {
    json!({"fact": fact, "subject": subject, "idle": idle, "amount": amount, "text": text})
}

// ---- §1 idle facts ----

/// The judged level of political power: the pick being saved for (politics.saving_for.cost) or the
/// plan's largest reserve (horizons[].targets.pp_reserve), plus [`PP_STEP`].
pub fn pp_level(snap: &Value, plan: Option<&Value>) -> f64 {
    let need = get(snap, &["politics", "saving_for", "cost"])
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let reserve = plan
        .and_then(|p| p.get("horizons"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|h| get(h, &["targets", "pp_reserve"]).and_then(Value::as_f64))
        .fold(0.0, f64::max);
    need.max(reserve) + PP_STEP
}

/// Free units of `total` once `assigned` is taken: an integer when both are integers (as Python).
fn free_of(total: &Value, assigned: Option<&Value>) -> Option<Value> {
    match (total.as_i64(), assigned.map_or(Some(0), Value::as_i64)) {
        (Some(t), Some(a)) => Some(json!((t - a).max(0))),
        _ => {
            let a = assigned.and_then(Value::as_f64).unwrap_or(0.0);
            Some(json!((total.as_f64()? - a).max(0.0)))
        }
    }
}

/// Every idle fact of one picture (the rows of idle_rows.facts, without key, lane or days).
pub fn idle_facts(snap: &Value, plan: Option<&Value>) -> Vec<Value> {
    let mut out = Vec::new();
    let alerts: Option<HashSet<&str>> = snap.get("alerts").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(|x| x.get("alert").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .collect()
    });

    for (fact, alert, what) in [
        ("focus", "no_national_focus", "focus slot"),
        ("officer_corps", "modify_officer_corps", "officer corps"),
        ("doctrine", "doctrines_available", "doctrine"),
        ("deployment", "deployment_ready", "deployment queue"),
    ] {
        out.push(match &alerts {
            None => row(
                fact,
                None,
                format!("{what}: the alerts were not read"),
                Value::Null,
                None,
            ),
            Some(set) => {
                let on = set.contains(alert);
                let text = if on {
                    format!("{what}: the game marks {alert}")
                } else {
                    format!("{what}: no mark")
                };
                row(fact, Some(on), text, Value::Null, None)
            }
        });
    }

    match get(snap, &["research", "slots"]).and_then(Value::as_array) {
        Some(slots) => {
            for s in slots.iter().filter(|s| s.is_object()) {
                let n = py_opt(s.get("slot"));
                let res = s.get("researching");
                let busy = res.is_some_and(truthy);
                let text = if busy {
                    format!("research slot {n} researches {}", py_opt(res))
                } else {
                    format!("research slot {n} researches nothing")
                };
                out.push(row(
                    "research_slot",
                    Some(!busy),
                    text,
                    Value::Null,
                    Some(n),
                ));
            }
        }
        None => out.push(row(
            "research_slot",
            None,
            "research slots unread".into(),
            Value::Null,
            None,
        )),
    }

    let lines_read = get(snap, &["production", "lines"]).is_some_and(Value::is_array)
        && get(snap, &["production", "lines_complete"]) != Some(&Value::Bool(false));
    for (fact, kind, assigned, what) in [
        (
            "military_factories",
            "military",
            "military_assigned",
            "military factories",
        ),
        ("dockyards", "naval", "naval_assigned", "dockyards"),
    ] {
        let total = get(snap, &["economy", "factories", kind]);
        let free = total
            .filter(|_| lines_read)
            .and_then(|t| free_of(t, get(snap, &["production", assigned])).map(|f| (t, f)));
        out.push(match free {
            None => row(fact, None, format!("{what} unread"), Value::Null, None),
            Some((total, free)) => {
                let idle = free.as_f64().is_some_and(|x| x > 0.0);
                let text = format!(
                    "{} of {} {what} on no production line",
                    py_str(&free),
                    py_str(total)
                );
                row(fact, Some(idle), text, free, None)
            }
        });
    }
    out.push(match get(snap, &["economy", "civilian_idle"]) {
        None => row(
            "civilian_factories",
            None,
            "civilian factories unread".into(),
            Value::Null,
            None,
        ),
        Some(civ) => {
            let idle = civ.as_f64().is_some_and(|x| x > 0.0);
            let text = format!("{} civilian factories idle", py_str(civ));
            row("civilian_factories", Some(idle), text, civ.clone(), None)
        }
    });

    match get(snap, &["politics", "political_power"]).and_then(Value::as_f64) {
        None => out.push(row(
            "political_power",
            None,
            "political power unread".into(),
            Value::Null,
            None,
        )),
        Some(pp) => {
            let level = pp_level(snap, plan);
            let at_cap = pp >= PP_CAP - 1.0;
            let tail = if at_cap {
                "at the cap: power is lost every day".to_string()
            } else {
                format!("against a judged level of {level:.0}")
            };
            let text = format!("political power {pp:.0} {tail}");
            let mut r = row(
                "political_power",
                Some(pp >= level),
                text,
                json!(round1(pp)),
                None,
            );
            r["level"] = json!(round1(level));
            r["at_cap"] = json!(at_cap);
            out.push(r);
        }
    }

    match get(snap, &["doctrines", "experience"]).and_then(Value::as_object) {
        Some(xp) => {
            // the cheapest buy per pool: min of the tracks' xp_cost and the grand doctrine's cost
            // (a later folder of the same pool replaces an earlier one, as the Python)
            let mut cheapest: HashMap<String, Value> = HashMap::new();
            for f in get(snap, &["doctrines", "folders"])
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(kind) = f
                    .get("xp_type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let mut costs: Vec<&Value> = f
                    .get("tracks")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.get("xp_cost"))
                    .filter(|c| truthy(c))
                    .collect();
                if let Some(g) = f.get("grand_xp_cost").filter(|g| truthy(g)) {
                    costs.push(g);
                }
                let min = costs.into_iter().min_by(|a, b| {
                    let (x, y) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
                    x.partial_cmp(&y).unwrap_or(Ordering::Equal)
                });
                if let Some(min) = min {
                    cheapest.insert(kind.to_string(), min.clone());
                }
            }
            let mut pools: Vec<(&String, &Value)> = xp.iter().collect();
            pools.sort_by(|a, b| a.0.cmp(b.0));
            for (pool, v) in pools {
                let Some(v) = v.as_f64() else { continue };
                let level = cheapest
                    .get(pool.as_str())
                    .cloned()
                    .unwrap_or_else(|| json!(XP_STEP));
                let lv = level.as_f64().unwrap_or(XP_STEP);
                let text = format!("{pool} experience {v:.0} (cheapest buy {lv:.0})");
                let mut r = row(
                    "experience",
                    Some(v >= lv),
                    text,
                    json!(round1(v)),
                    Some(pool.clone()),
                );
                r["level"] = level;
                out.push(r);
            }
        }
        None => out.push(row(
            "experience",
            None,
            "experience unread".into(),
            Value::Null,
            None,
        )),
    }

    let ops = get(snap, &["intelligence", "operatives"]).filter(|o| o.is_object());
    if ops.is_some() || alerts.is_some() {
        let idle_ops = ops.and_then(|o| o.get("idle")).filter(|v| !v.is_null());
        let recruit = alerts
            .as_ref()
            .is_some_and(|a| a.contains("operative_recruitable"));
        let idle = idle_ops.is_some_and(truthy) || recruit;
        let count = idle_ops
            .filter(|v| truthy(v))
            .map_or_else(|| "0".to_string(), py_str);
        let mark = if recruit {
            "; a slot can be recruited (the game's mark)"
        } else {
            ""
        };
        let amount = idle_ops.cloned().unwrap_or(Value::Null);
        out.push(row(
            "operatives",
            Some(idle),
            format!("{count} operative(s) idle{mark}"),
            amount,
            None,
        ));
    } else {
        out.push(row(
            "operatives",
            None,
            "operatives unread".into(),
            Value::Null,
            None,
        ));
    }

    match get(snap, &["air", "wings"]).and_then(Value::as_array) {
        Some(wings) => {
            let none: Vec<String> = wings
                .iter()
                .filter(|w| w.is_object() && !w.get("missions").is_some_and(truthy))
                .map(|w| py_opt(w.get("wing")))
                .collect();
            let text = format!(
                "{} of {} air wings without a mission{}",
                none.len(),
                wings.len(),
                named(&none)
            );
            out.push(row(
                "air_wings",
                Some(!none.is_empty()),
                text,
                json!(none.len()),
                None,
            ));
        }
        None => out.push(row(
            "air_wings",
            None,
            "air wings unread".into(),
            Value::Null,
            None,
        )),
    }

    match get(snap, &["navy", "fleets"]).and_then(Value::as_array) {
        Some(fleets) => {
            let tfs: Vec<&Value> = fleets
                .iter()
                .filter(|f| f.is_object())
                .flat_map(|f| {
                    f.get("task_forces")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                })
                .filter(|t| t.is_object())
                .collect();
            let hold: Vec<String> = tfs
                .iter()
                .filter(|t| {
                    let m = t.get("mission");
                    !m.is_some_and(truthy) || m.and_then(Value::as_str) == Some("hold")
                })
                .map(|t| py_opt(t.get("name")))
                .collect();
            let text = format!(
                "{} of {} task forces on hold with no mission{}",
                hold.len(),
                tfs.len(),
                named(&hold)
            );
            out.push(row(
                "fleets",
                Some(!hold.is_empty()),
                text,
                json!(hold.len()),
                None,
            ));
        }
        None => out.push(row(
            "fleets",
            None,
            "fleets unread".into(),
            Value::Null,
            None,
        )),
    }

    let divisions_read = get(snap, &["land", "division_count"]).is_some();
    match get(snap, &["land", "armies"])
        .and_then(Value::as_array)
        .filter(|_| divisions_read)
    {
        Some(armies) => {
            let bare: Vec<String> = armies
                .iter()
                .filter(|a| {
                    a.is_object()
                        && a.get("divisions").and_then(Value::as_f64).unwrap_or(0.0) > 0.0
                        && !a.get("orders").is_some_and(truthy)
                })
                .map(|a| py_opt(a.get("army")))
                .collect();
            let text = format!(
                "{} of {} armies without an order{}",
                bare.len(),
                armies.len(),
                named(&bare)
            );
            out.push(row(
                "armies",
                Some(!bare.is_empty()),
                text,
                json!(bare.len()),
                None,
            ));
        }
        None => out.push(row(
            "armies",
            None,
            "armies unread".into(),
            Value::Null,
            None,
        )),
    }
    out
}

/// The row key: `idle:<fact>` or `idle:<fact>:<subject>`.
pub fn key_of(row: &Value) -> String {
    let fact = row["fact"].as_str().unwrap_or_default();
    match row["subject"].as_str() {
        Some(sub) => format!("{CODE_PREFIX}{fact}:{sub}"),
        None => format!("{CODE_PREFIX}{fact}"),
    }
}

/// Game days (the monitor's `game_days`, year * 365 + day of year) -> "Y.MM.DD" (runlogs.date_of_days).
pub fn date_of_days(days: f64) -> String {
    let y = (days / 365.0).floor();
    let rest = days - y * 365.0;
    let m = (0..12usize)
        .rev()
        .find(|&i| (CUM[i] as f64) <= rest)
        .unwrap_or(0);
    let d = (rest - CUM[m] as f64) as i64 + 1;
    format!("{}.{:02}.{:02}", y as i64, m + 1, d)
}

/// The monitor's game days of a runtime game hour (the runtime counts from year -5000).
pub fn days_of_hour(hour: GameHour) -> f64 {
    hour as f64 / 24.0 - 5000.0 * 365.0
}

/// The idle rows with their spells: [`IdleRows::step`] after each full picture.
#[derive(Debug, Default, Clone)]
pub struct IdleRows {
    /// key -> game days the current idle spell began
    since: HashMap<String, f64>,
    /// the rows of the last step
    pub rows: Vec<Value>,
}

impl IdleRows {
    pub fn new() -> Self {
        Self::default()
    }

    /// The rows of one picture with key, lane, since, days_idle and read. `days` is the picture's
    /// game day ([`days_of_hour`]); idle true starts or extends a spell, idle false ends it, an
    /// unread fact (idle null) leaves the spell as it is.
    pub fn step(&mut self, snap: &Value, days: Option<f64>, plan: Option<&Value>) -> Vec<Value> {
        let mut rows = Vec::new();
        for mut r in idle_facts(snap, plan) {
            let key = key_of(&r);
            let idle = r["idle"].as_bool();
            match idle {
                Some(true) => {
                    if let Some(d) = days {
                        self.since.entry(key.clone()).or_insert(d);
                    }
                }
                Some(false) => {
                    self.since.remove(&key);
                }
                None => {}
            }
            let since = self.since.get(&key).copied();
            let lane = r["fact"]
                .as_str()
                .and_then(|f| rules()["idle_facts"].get(f))
                .and_then(|f| f.get("lane"))
                .cloned()
                .unwrap_or(Value::Null);
            r["key"] = json!(key);
            r["lane"] = lane;
            r["since"] = since.map_or(Value::Null, |s| json!(date_of_days(s)));
            r["days_idle"] = match (since, days) {
                (Some(s), Some(d)) => json!(round1(d - s)),
                _ if idle == Some(true) => json!(0.0),
                _ => Value::Null,
            };
            r["read"] = json!(if idle.is_none() { "unread" } else { "ok" });
            rows.push(r);
        }
        rows.sort_by(|a, b| {
            let (ia, ib) = (
                a["idle"] != Value::Bool(true),
                b["idle"] != Value::Bool(true),
            );
            let (da, db) = (
                a["days_idle"].as_f64().unwrap_or(0.0),
                b["days_idle"].as_f64().unwrap_or(0.0),
            );
            ia.cmp(&ib)
                .then(db.partial_cmp(&da).unwrap_or(Ordering::Equal))
                .then_with(|| a["key"].as_str().cmp(&b["key"].as_str()))
        });
        self.rows = rows.clone();
        rows
    }
}

/// Severity of an idle row raised as an issue: high for the focus, a research slot and military
/// factories, and for political power at the cap; medium otherwise.
pub fn idle_severity(row: &Value) -> &'static str {
    let high = matches!(
        row["fact"].as_str(),
        Some("focus" | "research_slot" | "military_factories")
    ) || (row["fact"].as_str() == Some("political_power")
        && row["at_cap"] == Value::Bool(true));
    if high {
        "high"
    } else {
        "medium"
    }
}

/// Whether an idle row is overdue: days idle beyond its fact's deadline in the current war state.
pub fn idle_overdue(row: &Value, at_war: bool) -> bool {
    let (deadline, _) = deadline_days(&key_of(row), at_war);
    row["days_idle"]
        .as_f64()
        .is_some_and(|d| d > deadline as f64)
}

// ---- §2 relevance ----

fn listed(table: &str, name: &str) -> bool {
    rules()[table]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(name)))
}

/// A class that exists only while the country is at war.
pub fn war_only(name: &str) -> bool {
    listed("war_only", name)
}

/// A class bound to the plan of a regime (dated checkpoints), moot once the regime changes.
pub fn regime_bound(name: &str) -> bool {
    listed("regime_bound", name)
}

/// The declared subject kind of a class (army, group, province, enemy, stack, fleet, ...).
pub fn subject_kind(name: &str) -> Option<&'static str> {
    rules()["subject_kind"].get(name).and_then(Value::as_str)
}

/// (class, subject) of an issue code: `duty:<class>:<subject>`, `game_alert:<name>[:<subject>]`,
/// `issue:<class>...` or `<class>[:<subject>]`; an explicit `subject` wins.
pub fn split_code(code: &str, subject: Option<&str>) -> (String, Option<String>) {
    let parts: Vec<&str> = code.split(':').collect();
    let explicit = subject.map(str::to_string);
    let joined = |from: usize| Some(parts[from..].join(":")).filter(|s| !s.is_empty());
    if matches!(parts[0], "duty" | "game_alert" | "issue") && parts.len() > 1 {
        let name = parts[1].to_string();
        let mut sub = joined(2);
        if parts[0] == "game_alert" && sub.as_deref() == Some(name.as_str()) {
            sub = None;
        }
        return (name, explicit.or(sub));
    }
    (parts[0].to_string(), explicit.or_else(|| joined(1)))
}

/// The regime signature of a full picture, `[country name, at war]`, or None when unreadable
/// (no country, or no `at_war` key in `wars`).
pub fn regime(snap: &Value) -> Option<Value> {
    let country = [snap.get("country"), snap.get("player")]
        .into_iter()
        .flatten()
        .find(|v| truthy(v))?;
    let at_war = snap.get("wars")?.as_object()?.get("at_war")?;
    Some(json!([py_str(country), truthy(at_war)]))
}

/// The picture reads no state controlled and no division.
pub fn country_gone(snap: &Value) -> bool {
    get(snap, &["wars", "states_controlled"])
        .and_then(Value::as_array)
        .is_some_and(|a| a.is_empty())
        && get(snap, &["land", "division_count"]).and_then(Value::as_f64) == Some(0.0)
}

fn battle_rows(snap: &Value) -> Option<&Vec<Value>> {
    let b = snap.get("battles").filter(|b| b.is_object())?;
    if b.get("readable") == Some(&Value::Bool(false)) {
        return None;
    }
    b.get("list")?.as_array()
}

/// True when a read present in the picture shows the subject no longer exists; an absent read is
/// never taken as a loss. Fleets, wings and other kinds are never gone by this rule.
pub fn subject_gone(name: &str, subject: Option<&str>, snap: &Value) -> bool {
    let kind = subject_kind(name);
    let divs = get(snap, &["land", "division_count"]);
    if kind == Some("stack") || name.starts_with("province_overstacked") {
        return divs.and_then(Value::as_f64) == Some(0.0);
    }
    let Some(sub) = subject.map(str::trim) else {
        return false;
    };
    match kind {
        Some(k @ ("army" | "group")) => {
            let (list, field) = if k == "army" {
                ("armies", "army")
            } else {
                ("groups", "group")
            };
            let Some(rows) = get(snap, &["land", list]).and_then(Value::as_array) else {
                return false;
            };
            divs.is_some()
                && !rows
                    .iter()
                    .filter_map(|r| r.get(field).filter(|v| !v.is_null()))
                    .any(|v| py_str(v).trim() == sub)
        }
        Some("province") => battle_rows(snap).is_some_and(|rows| {
            !rows
                .iter()
                .filter(|b| b.is_object())
                .any(|b| py_opt(b.get("province")) == sub)
        }),
        Some("enemy") => get(snap, &["wars", "enemies"])
            .and_then(Value::as_array)
            .is_some_and(|en| {
                let tags: HashSet<String> = en
                    .iter()
                    .map(|e| {
                        if e.is_object() {
                            py_opt(e.get("tag"))
                        } else {
                            py_str(e)
                        }
                    })
                    .collect();
                !sub.split('/').any(|t| tags.contains(t))
            }),
        _ => false,
    }
}

/// The cause an issue no longer has a subject in `snap` (country_gone, war_ended, regime_changed,
/// subject_gone, checked in that order), or None. `prev_regime` is the last picture's [`regime`];
/// the regime changed only when both are read and differ. The war state is the picture's own
/// `wars.at_war`, and war_ended needs that key present.
pub fn moot_cause(
    code: &str,
    subject: Option<&str>,
    snap: &Value,
    prev_regime: Option<&Value>,
) -> Option<&'static str> {
    if country_gone(snap) {
        return Some("country_gone");
    }
    let (name, sub) = split_code(code, subject);
    let war_read = snap
        .get("wars")
        .and_then(Value::as_object)
        .and_then(|w| w.get("at_war"));
    if war_only(&name) && war_read.is_some_and(|w| !truthy(w)) {
        return Some("war_ended");
    }
    let changed = match (prev_regime.filter(|p| !p.is_null()), regime(snap)) {
        (Some(prev), Some(now)) => *prev != now,
        _ => false,
    };
    if changed && regime_bound(&name) {
        return Some("regime_changed");
    }
    subject_gone(&name, sub.as_deref(), snap).then_some("subject_gone")
}

// ---- §3 rule lookup ----

fn table(name: &str, key: &str) -> Option<Value> {
    rules()[name].get(key).cloned()
}

/// The rule row of an issue code: `{class, lane, deadline_war_days, deadline_peace_days, why}`.
/// Lookup: `game_alert:<name>` by RULES[name], RULES[family(name)], ALERT_RULES[name]; `idle:<fact>`
/// by the idle fact table; `duty:<class>:<subject>` by RULES[class]; else RULES[code], RULES[code
/// before the first ':'], and the default rule.
pub fn rule_for(code: &str) -> Value {
    let default = || rules()["default_rule"].clone();
    let alert = code
        .strip_prefix("game_alert:")
        .and_then(|rest| rest.split(':').next())
        .filter(|n| !n.is_empty());
    if let Some(name) = alert {
        let family = rules()["alert_family"]
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or(name);
        return table("issue_rules", name)
            .or_else(|| table("issue_rules", family))
            .or_else(|| table("alert_rules", name))
            .unwrap_or_else(default);
    }
    if let Some(fact) = code
        .strip_prefix(CODE_PREFIX)
        .and_then(|rest| rest.split(':').next())
    {
        if let Some(mut found) = table("idle_facts", fact) {
            found["class"] = json!("idling");
            return found;
        }
    }
    if let Some(class) = code
        .strip_prefix("duty:")
        .and_then(|rest| rest.split(':').next())
    {
        if let Some(found) = table("issue_rules", class) {
            return found;
        }
    }
    let base = code.split(':').next().unwrap_or_default();
    table("issue_rules", code)
        .or_else(|| table("issue_rules", base))
        .unwrap_or_else(default)
}

/// The deadline in game days of an issue code in the current war state, with its reason.
pub fn deadline_days(code: &str, at_war: bool) -> (i64, String) {
    let rule = rule_for(code);
    let field = if at_war {
        "deadline_war_days"
    } else {
        "deadline_peace_days"
    };
    let days = rule[field].as_i64().unwrap_or(0);
    (days, rule["why"].as_str().unwrap_or_default().to_string())
}

// ---- §5 issues_open.json staleness ----

/// The game hour of "YYYY.MM.DD[.HH]", with the hour field (plan_predicate::date_hour ignores it).
pub fn game_hour(text: &str) -> Option<GameHour> {
    let day = crate::plan_predicate::date_hour(text)?;
    let hour = match text.trim().split(['.', '-']).nth(3) {
        Some(h) => h.parse::<i64>().ok().filter(|h| (0..24).contains(h))?,
        None => 0,
    };
    Some(day + hour)
}

/// The judgement of issues_open.json against the runtime's own clock and war read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Staleness {
    pub stale: bool,
    /// runtime game hour minus the file's last `date`
    pub lag: GameHour,
    /// game hours between the file's last two dates (None until known)
    pub gap: Option<GameHour>,
    /// the file's at_war differs from the runtime's own war read
    pub war_differs: bool,
}

impl Staleness {
    /// The step text of this state.
    pub fn text(&self) -> String {
        let gap = self
            .gap
            .map_or_else(|| "unknown".to_string(), |g| g.to_string());
        if self.war_differs {
            "issues_open stale: its at_war differs from the runtime's war read".to_string()
        } else if self.stale {
            format!(
                "issues_open stale: {} game hours behind (gap {gap})",
                self.lag
            )
        } else {
            format!(
                "issues_open current: {} game hours behind (gap {gap})",
                self.lag
            )
        }
    }
}

/// Stale when lag > 2 x gap (the monitor missed at least one write it would have made), or when the
/// file's at_war differs from the runtime's. `file_dates` are the file's dates in the order seen;
/// with one date the gap runs from it to `first_read` (the runtime's hour at its first read). A gap
/// that is not positive is unknown, and an unknown gap never judges lag.
pub fn staleness(
    file_dates: &[GameHour],
    first_read: Option<GameHour>,
    runtime_hour: GameHour,
    file_at_war: Option<bool>,
    runtime_at_war: Option<bool>,
) -> Staleness {
    let lag = file_dates.last().map_or(0, |d| runtime_hour - d);
    let gap = match file_dates {
        [.., a, b] => Some(b - a),
        [d] => first_read.map(|h| h - d),
        [] => None,
    }
    .filter(|g| *g > 0);
    let war_differs = matches!((file_at_war, runtime_at_war), (Some(f), Some(r)) if f != r);
    let stale = war_differs || gap.is_some_and(|g| lag > 2 * g);
    Staleness {
        stale,
        lag,
        gap,
        war_differs,
    }
}

/// [`staleness`] from the dates alone.
pub fn issues_stale(
    file_dates: &[GameHour],
    runtime_hour: GameHour,
    file_at_war: Option<bool>,
    runtime_at_war: Option<bool>,
) -> bool {
    staleness(file_dates, None, runtime_hour, file_at_war, runtime_at_war).stale
}

/// The runtime's memory of issues_open.json dates, for [`staleness`] with a step text once per
/// change of state.
#[derive(Debug, Default, Clone)]
pub struct IssuesWatch {
    dates: Vec<GameHour>,
    first_read: Option<GameHour>,
    reported: Option<bool>,
}

impl IssuesWatch {
    /// Record the file's `date` as read at the runtime's `runtime_hour`.
    pub fn saw(&mut self, file_date: GameHour, runtime_hour: GameHour) {
        if self.first_read.is_none() {
            self.first_read = Some(runtime_hour);
        }
        if self.dates.last() != Some(&file_date) {
            self.dates.push(file_date);
            if self.dates.len() > 2 {
                self.dates.remove(0);
            }
        }
    }

    /// The judgement now, and the step text when the state changed (the first call reports only
    /// a stale file).
    pub fn check(
        &mut self,
        runtime_hour: GameHour,
        file_at_war: Option<bool>,
        runtime_at_war: Option<bool>,
    ) -> (Staleness, Option<String>) {
        let s = staleness(
            &self.dates,
            self.first_read,
            runtime_hour,
            file_at_war,
            runtime_at_war,
        );
        let note = match self.reported {
            None => s.stale,
            Some(prev) => prev != s.stale,
        }
        .then(|| s.text());
        self.reported = Some(s.stale);
        (s, note)
    }
}

#[cfg(test)]
#[path = "exec_monitor_tests.rs"]
mod tests;
