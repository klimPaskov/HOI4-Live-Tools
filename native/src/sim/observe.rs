//! Observations: the battle model against battles the game fought (seat M, c10, 13 Dec).
//!
//! Two pure helpers the offline validation drives (c10/model/validate.py through the ignored test
//! `observe_files` below), plus the record writer:
//! - [`history_table`]: every history template of the named countries at their history start
//!   (technologies, doctrines, designs of the files), with the division statistics the model uses;
//! - [`predict`]: one recorded line-up (statistics, strength and organisation now, the side
//!   factors) run hour by hour by [`combat::run`]; the hours predicted come back as cumulative
//!   organisation and strength taken per side, plus the winner and the end hour.
//!
//! Nothing here names a country, a state or a date; the cases carry them as data.
use super::combat::{self, Rules, Setup, Side, Unit};
use super::{compute, resolve, Game};
use serde_json::{json, Map, Value};

/// The unit of a case row: {soft, hard, defense, breakthrough, armor, piercing, hardness, width,
/// hp, org_max, strength, org}.
pub fn unit_of(v: &Value) -> Unit {
    let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
    Unit {
        name: v["name"].as_str().unwrap_or("").to_string(),
        soft: f("soft"),
        hard: f("hard"),
        defense: f("defense"),
        breakthrough: f("breakthrough"),
        armor: f("armor"),
        piercing: f("piercing"),
        hardness: f("hardness"),
        width: f("width"),
        hp: f("hp"),
        org_max: f("org_max"),
        strength: f("strength"),
        org: f("org"),
    }
}

/// Every history template of each tag, resolved at the tag's history start plus `extra` technologies
/// (an estimate of what the country has researched since: VALIDATION-1 section 4), with its statistics.
pub fn history_table(g: &Game, tags: &[String], extra: &[String]) -> Value {
    let mut out = Map::new();
    for tag in tags {
        let mut rows = Vec::new();
        for t in super::units::file_templates(&g.history, tag) {
            let mut a = Map::new();
            a.insert("country".into(), json!(tag));
            a.insert("state".into(), json!("start"));
            let Ok(mut q) = resolve(None, g, &json!(t.name), &a, false) else {
                continue;
            };
            q.techs.extend(extra.iter().cloned());
            let Ok((d, _, _)) = compute(g, &q) else {
                continue;
            };
            let n = |x: f64| if x.is_nan() { 0.0 } else { x };
            rows.push(json!({"name": t.name, "width": d.width, "hp": d.hp, "org_max": d.organisation,
                "soft": d.soft_attack, "hard": d.hard_attack, "defense": d.defense,
                "breakthrough": d.breakthrough, "armor": n(d.armor), "piercing": n(d.piercing),
                "hardness": d.hardness, "ic": d.ic, "battalions": t.battalions, "support": t.support}));
        }
        out.insert(tag.clone(), Value::Array(rows));
    }
    Value::Object(out)
}

/// One case: {width, directions, hours, attacker: {attack_mult, defence_mult, units: [..]},
/// defender: {..}} -> {org: [[att, def] cumulative per hour], str: [..], winner, end_hour,
/// org_left: [att, def], str_left: [att, def]}.
pub fn predict(rules: &Rules, case: &Value) -> Value {
    let side = |v: &Value| Side {
        units: v["units"]
            .as_array()
            .into_iter()
            .flatten()
            .map(unit_of)
            .collect(),
        attack_mult: v["attack_mult"].as_f64().unwrap_or(1.0),
        defence_mult: v["defence_mult"].as_f64().unwrap_or(1.0),
    };
    let join = |v: &Value| -> Vec<usize> {
        v["join_hour"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| h.as_u64().unwrap_or(0) as usize)
            .collect()
    };
    let joins = [join(&case["attacker"]), join(&case["defender"])];
    let setup = Setup {
        width: case["width"].as_f64().unwrap_or(70.0),
        directions: case["directions"].as_u64().unwrap_or(1).max(1) as usize,
        hours: case["hours"].as_u64().unwrap_or(24).clamp(1, 1440) as usize,
    };
    let (a, d) = (side(&case["attacker"]), side(&case["defender"]));
    let out = combat::run_joined(rules, &setup, &a, &d, [&joins[0], &joins[1]]);
    // the executor's aggregate answer on the same start (odds.rs), engaged units only
    let engaged = |s: &Side, j: &[usize]| -> Vec<Unit> {
        s.units
            .iter()
            .enumerate()
            .filter(|(i, _)| j.get(*i).copied().unwrap_or(0) == 0)
            .map(|(_, u)| u.clone())
            .collect()
    };
    let cond = super::odds::Conditions {
        width: setup.width,
        attack_extra: [a.attack_mult - 1.0, d.attack_mult - 1.0],
        defence_extra: [a.defence_mult - 1.0, d.defence_mult - 1.0],
        estimated: [
            case["estimated"][0].as_bool().unwrap_or(false),
            case["estimated"][1].as_bool().unwrap_or(false),
        ],
        ..Default::default()
    };
    let agg = super::odds::rates(
        rules,
        &engaged(&a, &joins[0]),
        &engaged(&d, &joins[1]),
        &cond,
    );
    let od = super::odds::odds(rules, &a.units, &d.units, &cond, setup.hours as f64);
    let (mut o, mut s) = ([0.0f64; 2], [0.0f64; 2]);
    let mut org = Vec::new();
    let mut st = Vec::new();
    for h in &out.hours {
        for i in 0..2 {
            o[i] += h.org_taken[i];
            s[i] += h.str_taken[i];
        }
        org.push(json!([o[0], o[1]]));
        st.push(json!([s[0], s[1]]));
    }
    let left = |i: usize, f: &dyn Fn(&Unit) -> f64| out.units[i].iter().map(f).sum::<f64>();
    json!({"org": org, "str": st, "winner": out.winner, "end_hour": out.end_hour,
        "agg": {"org": agg.org, "str": agg.str, "engaged": agg.engaged},
        "odds": {"p_win": od.p_win, "hours": if od.hours.is_finite() { od.hours } else { -1.0 }, "lasts": [
            if od.lasts[0].is_finite() { od.lasts[0] } else { -1.0 },
            if od.lasts[1].is_finite() { od.lasts[1] } else { -1.0 }]},
        "org_left": [left(0, &|u| u.org), left(1, &|u| u.org)],
        "str_left": [left(0, &|u| u.strength), left(1, &|u| u.strength)]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Offline validation driver (never in CI):
    /// HOI4_GAME_DIR=<game> OBS_MODE=table OBS_TAGS=A,B OBS_OUT=f cargo test --release observe_files -- --ignored
    /// HOI4_GAME_DIR=<game> OBS_MODE=predict OBS_IN=cases.jsonl OBS_OUT=f ...
    #[test]
    #[ignore]
    fn observe_files() {
        let game = PathBuf::from(std::env::var("HOI4_GAME_DIR").expect("HOI4_GAME_DIR"));
        let g = Game::load(&game, &[]);
        let out = std::env::var("OBS_OUT").expect("OBS_OUT");
        match std::env::var("OBS_MODE").as_deref() {
            Ok("table") => {
                let tags: Vec<String> = std::env::var("OBS_TAGS")
                    .unwrap_or_default()
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                let extra: Vec<String> = std::env::var("OBS_TECHS")
                    .unwrap_or_default()
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                std::fs::write(&out, history_table(&g, &tags, &extra).to_string()).unwrap();
            }
            _ => {
                let rules = super::super::battle::rules(&g).unwrap();
                let text = std::fs::read_to_string(std::env::var("OBS_IN").unwrap()).unwrap();
                let mut lines = Vec::new();
                for l in text.lines().filter(|l| !l.trim().is_empty()) {
                    let case: Value = serde_json::from_str(l).unwrap();
                    let mut p = predict(&rules, &case);
                    p["key"] = case["key"].clone();
                    lines.push(p.to_string());
                }
                std::fs::write(&out, lines.join("\n")).unwrap();
            }
        }
    }
}
