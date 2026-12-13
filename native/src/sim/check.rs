//! `hoi4_sim op=check` and `op=records` (DESIGN 3.5, 8; build step 3): predictions of our own
//! battles scored against what the game measures, with provenance, and the model's health.
//!
//! `check` reads `hoi4_battles` (OUR battles only; a pure memory read, no pause). A battle seen for
//! the first time whose two lines resolve (our templates live, the enemy's from its history
//! files: FAIR) gets a PREDICTION: the expected organisation and strength damage each side takes
//! per hour for the next 24 hours from the line-up and state the read shows, with the battle's
//! own lines (terrain, river, fort, planning) applied, and the 95% band of hits and dice. Once
//! SCORE_AFTER hours have passed in that battle, the damage each side has taken since the
//! prediction (the side counters of the read) is scored against the predicted sum and band: an
//! OBSERVATION record, and the mechanic's health window (`land.org_damage`, `land.str_damage`)
//! moves. A mechanic is SUSPECT when 3 of its last 10 scores fall outside the band, or when the
//! mean signed error exceeds the mean band half-width over 8 or more (DESIGN 8). A prediction made
//! on other files (a group hash changed) is marked stale, not scored.
//!
//! Files (RUN/sim/, outside Git): predictions.json, health.json, records.jsonl (shared with
//! op=division's records).
use super::battle::{self, MODEL};
use super::combat::{self, Setup, Side, Unit};
use super::{resolve, seen, Game};
use crate::error::Result;
use crate::testplan::Host;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// Hours a battle must run after its prediction before it is scored (DESIGN 3.5: "at least 6").
pub const SCORE_AFTER: i64 = 6;
/// Hours predicted ahead.
pub const AHEAD: usize = 24;
/// The health window per mechanic.
pub const WINDOW: usize = 10;

const METRICS: [(&str, &str); 4] = [
    ("attacker_org_damage_taken", "land.org_damage"),
    ("defender_org_damage_taken", "land.org_damage"),
    ("attacker_str_damage_taken", "land.str_damage"),
    ("defender_str_damage_taken", "land.str_damage"),
];

fn read_json(p: &Path) -> Value {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

fn write_json(p: &Path, v: &Value) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, p);
    }
}

pub fn append_record(run: &Path, rec: &Value) {
    let dir = run.join("sim");
    let _ = std::fs::create_dir_all(&dir);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("records.jsonl"))
    {
        let _ = writeln!(f, "{rec}");
    }
}

/// The side counters of a battle read: [org taken, strength taken] per side.
fn taken(b: &Value) -> [f64; 4] {
    let f = |s: &str, k: &str| b[s][k].as_f64().unwrap_or(0.0);
    [
        f("attacker", "org_damage_taken"),
        f("defender", "org_damage_taken"),
        f("attacker", "strength_damage_taken"),
        f("defender", "strength_damage_taken"),
    ]
}

/// One mechanic's health from its window of scores; pure. (suspect, outside count, n)
pub fn health_of(window: &[Value]) -> (bool, usize, usize) {
    let n = window.len();
    let outside = window
        .iter()
        .filter(|s| s["within"] == json!(false))
        .count();
    let mean = |k: &str| {
        if n == 0 {
            0.0
        } else {
            window.iter().filter_map(|s| s[k].as_f64()).sum::<f64>() / n as f64
        }
    };
    let biased = n >= 8 && mean("error").abs() > mean("half_band");
    (outside >= 3 || biased, outside, n)
}

/// The mechanics now suspect in this run's model health.
pub fn suspects(run: &Path) -> Vec<String> {
    let h = read_json(&run.join("sim").join("health.json"));
    let mut out = Vec::new();
    for (k, w) in h.as_object().into_iter().flatten() {
        let w: Vec<Value> = w.as_array().cloned().unwrap_or_default();
        let (s, o, n) = health_of(&w);
        if s {
            out.push(format!("{k} ({o} of the last {n} outside the band)"));
        }
    }
    out
}

/// The line-up of one side of a battle read: (tag, template, strength, org, width) per division.
fn rows(side: &Value) -> Vec<(String, String, f64, f64)> {
    side["engaged_divisions"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(side["reserve_divisions"].as_array().into_iter().flatten())
        .filter_map(|d| {
            Some((
                d["tag"].as_str()?.to_string(),
                d["template"].as_str()?.to_string(),
                d["strength"].as_f64()?,
                d["org"].as_f64()?,
            ))
        })
        .collect()
}

/// The factors the read's lines give each side's attack: terrain, river (the worst crossing),
/// fort (BASE_FORT_PENALTY x level) and planning, as (1 + value); supply is named, not applied.
pub fn line_factors(g: &Game, b: &Value) -> ([f64; 2], Vec<String>) {
    let mut f = [1.0, 1.0];
    let mut named = Vec::new();
    for l in b["lines"].as_array().into_iter().flatten() {
        let side = if l["side"] == json!("defender") { 1 } else { 0 };
        let kind = l["line"].as_str().unwrap_or("");
        let v = match kind {
            "terrain" | "planning" => l["value"].as_f64(),
            "river" => l["crossings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["value"].as_f64())
                .reduce(f64::min),
            "fort" => l["level"]
                .as_f64()
                .zip(g.defines.num("NMilitary.BASE_FORT_PENALTY"))
                .map(|(lv, p)| lv * p),
            _ => None,
        };
        match v {
            // the fort is the attacker's penalty, read on the defender's side
            Some(v) if kind == "fort" => {
                f[0] *= (1.0 + v).max(0.0);
                named.push(format!("fort {v:+}"));
            }
            Some(v) => {
                f[side] *= (1.0 + v).max(0.0);
                named.push(format!(
                    "{kind} {v:+} ({})",
                    if side == 0 { "attacker" } else { "defender" }
                ));
            }
            None => named.push(format!("{kind} named, not applied")),
        }
    }
    (f, named)
}

/// A prediction of one battle from its read, or why none can be made.
pub fn predict(
    g: &Game,
    rules: &combat::Rules,
    b: &Value,
    ours: &dyn Fn(&str) -> Option<Unit>,
    our_side: usize,
) -> std::result::Result<Value, String> {
    let mut sides: [Vec<Unit>; 2] = [Vec::new(), Vec::new()];
    let mut unresolved = Vec::new();
    for (i, s) in ["attacker", "defender"].iter().enumerate() {
        for (tag, tpl, strength, org) in rows(&b[*s]) {
            let base = if i == our_side {
                ours(&tpl)
            } else {
                let mut a = Map::new();
                a.insert("country".into(), json!(tag));
                a.insert("state".into(), json!("start"));
                resolve(None, g, &json!(tpl), &a, false)
                    .ok()
                    .and_then(|q| battle::unit_of(g, &q, 1.0, 1.0).ok())
            };
            match base {
                Some(mut u) => {
                    // the read's live state; flat organisation from technologies can lift the
                    // maximum above the files' base
                    u.hp = u.hp.max(strength);
                    u.org_max = u.org_max.max(org);
                    u.strength = strength;
                    u.org = org;
                    sides[i].push(u);
                }
                None => unresolved.push(format!("{tag}/{tpl}")),
            }
        }
    }
    if !unresolved.is_empty() {
        unresolved.sort();
        unresolved.dedup();
        return Err(format!("not resolved: {}", unresolved.join(", ")));
    }
    if sides[0].is_empty() || sides[1].is_empty() {
        return Err("a side without divisions".into());
    }
    let (f, named) = line_factors(g, b);
    let width = b["width"]["attacker_max"]
        .as_f64()
        .or_else(|| b["width"]["terrain"].as_f64())
        .unwrap_or(0.0);
    if width <= 0.0 {
        return Err("no battle width in the read".into());
    }
    let setup = Setup {
        width,
        directions: b["width"]["directions"].as_u64().unwrap_or(1) as usize,
        hours: AHEAD,
    };
    let [a, d] = sides;
    let out = combat::run(
        rules,
        &setup,
        &Side {
            units: a,
            attack_mult: f[0],
            defence_mult: 1.0,
            join_hour: Vec::new(),
        },
        &Side {
            units: d,
            attack_mult: f[1],
            defence_mult: 1.0,
            join_hour: Vec::new(),
        },
    );
    Ok(json!({
        "curve": out.hours.iter().map(|h| json!([h.org_taken[0], h.org_taken[1], h.str_taken[0], h.str_taken[1],
            h.org_var[0], h.org_var[1], h.str_var[0], h.str_var[1]])).collect::<Vec<_>>(),
        "applied": named,
    }))
}

/// Score one prediction against a later read of the same battle; pure. Returns the four
/// (metric, mechanic, predicted, band half-width, observed, within) rows.
/// One scored mechanic: (mechanic, label, predicted, observed, band, inside the band).
pub type Scored = (String, String, f64, f64, f64, bool);

pub fn score(pred: &Value, b: &Value) -> Option<Vec<Scored>> {
    let h0 = pred["hours0"].as_i64()?;
    let dh = b["hours"].as_i64()? - h0;
    if dh < SCORE_AFTER {
        return None;
    }
    let curve = pred["curve"].as_array()?;
    let n = (dh as usize).min(curve.len());
    let now = taken(b);
    let t0: Vec<f64> = pred["taken0"]
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    let mut out = Vec::new();
    for (m, (metric, mech)) in METRICS.iter().enumerate() {
        let (mut mean, mut var) = (0.0, 0.0);
        for h in curve.iter().take(n) {
            mean += h[m].as_f64().unwrap_or(0.0);
            var += h[m + 4].as_f64().unwrap_or(0.0);
        }
        // hours past the predicted curve: the last hour's rate
        if (dh as usize) > n {
            if let Some(last) = curve.last() {
                let extra = (dh as usize - n) as f64;
                mean += extra * last[m].as_f64().unwrap_or(0.0);
                var += extra * last[m + 4].as_f64().unwrap_or(0.0);
            }
        }
        // the dice band plus the MEASURED input error (c10/model/VALIDATION-1: statistics,
        // tactics, air and the rest vary a side's hourly loss by sd 0.74 in ln on recorded
        // battles); without it every honest prediction scored outside and the health went SUSPECT
        let dice = 1.96 * var.sqrt();
        let spread = (1.96 * super::odds::FIT.sd_rate).exp();
        let (lo, hi) = (mean / spread - dice, mean * spread + dice);
        let half = hi - mean;
        let obs = now[m] - t0.get(m).copied().unwrap_or(0.0);
        let within = obs >= lo && obs <= hi;
        out.push((
            metric.to_string(),
            mech.to_string(),
            mean,
            half,
            obs,
            within,
        ));
    }
    Some(out)
}

/// `op: check`.
pub fn call(host: &dyn Host, g: &Game) -> Result<Value> {
    let run = host.run_dir();
    let rules = battle::rules(g)?;
    let read = host.call("hoi4_battles", &json!({"divisions": true}))?;
    let date = read["date"]["iso"].as_str().unwrap_or("").to_string();
    // the SEEN store grows from the same read
    if let Some(r) = run.as_deref() {
        let mut store = seen::load(r);
        seen::observe(&mut store, &read);
        seen::save(r, &store);
    }
    let pfile = run
        .as_deref()
        .map(|r| r.join("sim").join("predictions.json"));
    let hfile = run.as_deref().map(|r| r.join("sim").join("health.json"));
    let mut preds = pfile.as_deref().map(read_json).unwrap_or_else(|| json!({}));
    let mut health = hfile.as_deref().map(read_json).unwrap_or_else(|| json!({}));
    let hashes = json!(g.hashes);
    // our templates, each resolved once per call (live: held equipment, techs, doctrines)
    let mut own: BTreeMap<String, Option<Unit>> = BTreeMap::new();
    let (mut predicted, mut scored, mut stale, mut skipped) = (0, 0, 0, Vec::new());
    let mut lines: Vec<String> = Vec::new();
    for b in read["list"].as_array().into_iter().flatten() {
        let our_side = match b["our_side"].as_str() {
            Some("attacker") => 0,
            Some("defender") => 1,
            _ => continue,
        };
        let id = b["id"].as_i64().unwrap_or(0).to_string();
        if preds[&id].is_null() {
            for (_, tpl, _, _) in rows(
                &b[if our_side == 0 {
                    "attacker"
                } else {
                    "defender"
                }],
            ) {
                own.entry(tpl.clone()).or_insert_with(|| {
                    resolve(Some(host), g, &json!(tpl), &Map::new(), true)
                        .ok()
                        .and_then(|q| battle::unit_of(g, &q, 1.0, 1.0).ok())
                });
            }
            let lookup = |t: &str| own.get(t).cloned().flatten();
            match predict(g, &rules, b, &lookup, our_side) {
                Ok(mut p) => {
                    p["hours0"] = b["hours"].clone();
                    p["taken0"] = json!(taken(b));
                    p["at"] = json!(date);
                    p["terrain"] = b["terrain"].clone();
                    p["our_side"] = json!(our_side);
                    p["model"] = json!(MODEL);
                    p["groups"] = hashes.clone();
                    preds[&id] = p;
                    predicted += 1;
                }
                Err(why) => skipped.push(format!("battle {id}: {why}")),
            }
            continue;
        }
        let p = preds[&id].clone();
        if p["status"].is_string() {
            continue;
        }
        if p["groups"] != hashes || p["model"] != json!(MODEL) {
            preds[&id]["status"] = json!("stale");
            stale += 1;
            continue;
        }
        let Some(rows) = score(&p, b) else { continue };
        scored += 1;
        let dh = b["hours"].as_i64().unwrap_or(0) - p["hours0"].as_i64().unwrap_or(0);
        let mut all_within = true;
        for (metric, mech, mean, half, obs, within) in rows {
            all_within &= within;
            let entry = json!({"battle": id, "metric": metric, "predicted": mean, "observed": obs,
                "error": obs - mean, "half_band": half, "within": within});
            let w = health[&mech].as_array().cloned().unwrap_or_default();
            let mut w: Vec<Value> = w.into_iter().rev().take(WINDOW - 1).collect();
            w.reverse();
            w.push(entry);
            health[&mech] = json!(w);
            if let Some(r) = run.as_deref() {
                append_record(
                    r,
                    &json!({
                    "id": format!("o-{id}-{metric}"), "kind": "observation", "mechanic": [mech],
                    "status": if within { "confirmed" } else { "refuted" },
                    "label": "reconstructed_re",
                    "statement": format!("battle {id} ({}) hours {}..{}: {metric} predicted {:.2} (95% band +-{:.2}), observed {:.2}",
                        p["terrain"].as_str().unwrap_or("?"), p["hours0"], b["hours"], mean, half, obs),
                    "prediction": {"metric": metric, "mean": mean, "band95": [mean - half, mean + half]},
                    "observation": {"value": obs, "source": format!("hoi4_battles {id} h{}-h{}", p["hours0"], b["hours"]), "at": date},
                    "provenance": {"model": MODEL, "groups": g.hashes, "files": g.label,
                        "mode": if host.campaign() { "campaign" } else { "testing" }, "enemy_source": "files"},
                    "evidence": [p["applied"].clone()]}),
                );
            }
        }
        preds[&id]["status"] = json!(if all_within { "confirmed" } else { "refuted" });
        lines.push(format!(
            "battle {id}: {} over {dh} h",
            if all_within {
                "within the band"
            } else {
                "outside the band"
            }
        ));
    }
    if let (Some(pf), Some(hf)) = (pfile.as_deref(), hfile.as_deref()) {
        write_json(pf, &preds);
        write_json(hf, &health);
    }
    let mut mech_lines = Vec::new();
    for (k, w) in health.as_object().into_iter().flatten() {
        let w: Vec<Value> = w.as_array().cloned().unwrap_or_default();
        let (s, o, n) = health_of(&w);
        mech_lines.push(format!(
            "{k} {} {}/{n} within the band{}",
            if s { "SUSPECT" } else { "ok" },
            n - o,
            if s { " (queued for E1-E5 / RE)" } else { "" }
        ));
    }
    Ok(json!({
        "op": "check",
        "result": format!("{predicted} predicted, {scored} scored, {stale} stale{}", if lines.is_empty() { String::new() } else { format!("; {}", lines.join("; ")) }),
        "health": if mech_lines.is_empty() { "no scored prediction yet".to_string() } else { mech_lines.join("; ") },
        "skipped": skipped,
        "uncertainty": format!("{}; {}; the band covers hits and dice only, not the unknown modifiers", battle::SWITCHES, battle::NOT_MODELLED),
        "provenance": super::provenance(g, MODEL),
        "store": if run.is_some() { "RUN/sim/predictions.json, health.json, records.jsonl" } else { "no run folder: nothing kept" },
    }))
}

/// `op: records`: the records of this run, filtered.
pub fn records(host: &dyn Host, args: &Map<String, Value>) -> Result<Value> {
    let Some(run) = host.run_dir() else {
        return Ok(json!({"op": "records", "records": [], "note": "no run folder"}));
    };
    let text = std::fs::read_to_string(run.join("sim").join("records.jsonl")).unwrap_or_default();
    let want = |k: &str| args.get(k).and_then(Value::as_str);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
    let mut out: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| want("status").is_none_or(|s| r["status"] == json!(s)))
        .filter(|r| want("kind").is_none_or(|s| r["kind"] == json!(s)))
        .filter(|r| {
            want("mechanic").is_none_or(|m| {
                r["mechanic"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|x| x.as_str().is_some_and(|x| x.starts_with(m)))
                })
            })
        })
        .collect();
    let total = out.len();
    if out.len() > limit {
        out.drain(..out.len() - limit);
    }
    Ok(json!({"op": "records", "total": total, "shown": out.len(),
        "suspect": suspects(&run), "records": out}))
}

#[cfg(test)]
mod band_tests {
    use super::*;

    /// OBSERVATION (VALIDATION-1 section 6): recorded intervals lose x0.39..x2.6 of the prediction
    /// at 80%; a side losing twice the prediction is inside the 95% band, six times is outside.
    #[test]
    fn the_band_carries_the_measured_input_error() {
        let pred = json!({"hours0": 10, "taken0": [0.0, 0.0, 0.0, 0.0],
            "curve": (0..24).map(|_| json!([0.5, 0.5, 0.2, 0.2, 0.0, 0.0, 0.0, 0.0])).collect::<Vec<_>>()});
        let at = |org: f64| {
            json!({"hours": 22,
            "attacker": {"org_damage_taken": org, "strength_damage_taken": 2.4},
            "defender": {"org_damage_taken": 6.0, "strength_damage_taken": 2.4}})
        };
        let s = score(&pred, &at(12.0)).unwrap();
        assert!(s[0].5 && s[1].5 && s[2].5, "{s:?}");
        let s = score(&pred, &at(36.0)).unwrap();
        assert!(!s[0].5, "{s:?}");
    }
}
