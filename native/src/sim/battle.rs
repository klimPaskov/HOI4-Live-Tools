//! `hoi4_sim op=battle` (DESIGN 3.2, build step 3, expected-value mode): two sides of templates on
//! a terrain of the loaded files, hour by hour (combat.rs). Comparisons are worth more than the
//! absolute level: the unknown modifiers (air, leaders, entrenchment, experience, night, tactics)
//! are inputs or named, never guessed.
use super::combat::{self, Hour, Outcome, Rules, Setup, Side, Unit};
use super::{compute, fmt, resolve, thousands, Game, Question};
use crate::error::{Error, Result};
use crate::testplan::Host;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// The combat model's version: part of every battle record, changed when the round changes.
pub const MODEL: &str = "land-ev-1";

/// What every battle answer names as not modelled (DESIGN 10).
pub const NOT_MODELLED: &str = "not modelled: air superiority and CAS, leaders and their traits, entrenchment, experience, night and weather, tactics, initiative and the reinforce chance (reserves join at once), the side order within an hour (simultaneous), the stochastic rounding of attacks and of the defence fraction (RE 2.4), country spirits and MIOs";

/// The switches of the round with their current choice and the evidence label.
pub const SWITCHES: &str = "hit rules, defence pool shared per target and hour, AOS dice replace, strength step max(0.1, floor10): reconstructed_re (RE-FIRST-TARGET 2, needs E1-E5); target split and score: reconstructed_re (medium, E6); over-width and stacking on attack and defence: files + needs_experiment E5; terrain, river, fort and planning as (1 + value) on the attacker's (planning: that side's) attack: files/community, needs_experiment E7/E10/E13";

pub fn rules(g: &Game) -> Result<Rules> {
    Rules::from_defines(&g.defines).map_err(|m| {
        Error::new(
            "unknown_define",
            format!("the loaded defines lack {}: no battle", m.join(", ")),
        )
    })
}

/// A division of a resolved template at a fill (strength and organisation shares).
pub fn unit_of(g: &Game, q: &Question, strength: f64, org: f64) -> Result<Unit> {
    let (d, _, _) = compute(g, q)?;
    Ok(Unit {
        name: q.name.clone(),
        soft: d.soft_attack,
        hard: d.hard_attack,
        defense: d.defense,
        breakthrough: d.breakthrough,
        armor: if d.armor.is_nan() { 0.0 } else { d.armor },
        piercing: if d.piercing.is_nan() { 0.0 } else { d.piercing },
        hardness: d.hardness,
        width: d.width,
        hp: d.hp,
        org_max: d.organisation,
        strength: d.hp * strength,
        org: d.organisation * org,
    })
}

/// The IC a side's lost strength costs: per division the strength share lost x
/// EQUIPMENT_COMBAT_LOSS_FACTOR x its IC.
fn ic_lost(rules: &Rules, start: &[Unit], end: &[Unit], ic: &[f64]) -> f64 {
    start
        .iter()
        .zip(end)
        .zip(ic)
        .map(|((s, e), ic)| {
            if s.hp > 0.0 {
                (s.strength - e.strength).max(0.0) / s.hp * rules.equipment_loss * ic
            } else {
                0.0
            }
        })
        .sum()
}

/// Sums over the first `n` hours: (taken, variance) per side for organisation and strength.
pub fn totals(hours: &[Hour], n: usize) -> ([f64; 2], [f64; 2], [f64; 2], [f64; 2]) {
    let (mut o, mut s, mut ov, mut sv) = ([0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2]);
    for h in hours.iter().take(n) {
        for i in 0..2 {
            o[i] += h.org_taken[i];
            s[i] += h.str_taken[i];
            ov[i] += h.org_var[i];
            sv[i] += h.str_var[i];
        }
    }
    (o, s, ov, sv)
}

struct SideSpec {
    q: Question,
    n: usize,
    strength: f64,
    org: f64,
    attack: f64,
    defence: f64,
    planning: f64,
    label: String,
}

fn side_spec(host: &dyn Host, g: &Game, v: &Value, role: &str, live: bool) -> Result<SideSpec> {
    let o = v
        .as_object()
        .ok_or_else(|| super::bad(format!("{role} must be {{template, country, n, ..}}")))?;
    let tpl = o
        .get("template")
        .ok_or_else(|| super::bad(format!("{role}.template required")))?;
    let own = !o.contains_key("country");
    let mut a = Map::new();
    if let Some(c) = o.get("country") {
        a.insert("country".into(), c.clone());
        a.insert("state".into(), json!("start"));
    }
    let q = match resolve(if own && live { Some(host) } else { None }, g, tpl, &a, own) {
        Ok(q) => q,
        Err(e) if e.code == "template_unknown" && !own && host.campaign() => {
            return Err(Error::new(
                "fair_rule_refused",
                format!("fair.hidden_intel: in a campaign an enemy template comes only from its history files or from our battles; {}", e.message),
            ))
        }
        Err(e) => return Err(e),
    };
    let f = |k: &str, d: f64| o.get(k).and_then(Value::as_f64).unwrap_or(d);
    let n = o
        .get("n")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 200) as usize;
    let label = format!(
        "{n} x {}{}",
        q.name,
        q.country
            .as_deref()
            .map(|c| format!(" ({c})"))
            .unwrap_or_default()
    );
    Ok(SideSpec {
        q,
        n,
        strength: f("strength", 1.0).clamp(0.0, 1.0),
        org: f("org", 1.0).clamp(0.0, 1.0),
        attack: f("attack", 0.0),
        defence: f("defence", 0.0),
        planning: f("planning", 0.0),
        label,
    })
}

/// The answer of `op: battle`.
pub fn call(host: &dyn Host, g: &Game, args: &Map<String, Value>, live: bool) -> Result<Value> {
    let rules = rules(g)?;
    let att = side_spec(
        host,
        g,
        args.get("attacker").unwrap_or(&Value::Null),
        "attacker",
        live,
    )?;
    let def = side_spec(
        host,
        g,
        args.get("defender").unwrap_or(&Value::Null),
        "defender",
        live,
    )?;
    let directions = args
        .get("directions")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4) as usize;
    let mut named: Vec<String> = Vec::new();
    let (width, terrain_attack, terrain) = match args.get("terrain").and_then(Value::as_str) {
        Some(t) => {
            let (w, sw, a) = g.terrain.get(t).copied().ok_or_else(|| {
                Error::new(
                    "terrain_unknown",
                    format!(
                        "No land terrain \"{t}\" in the loaded common/terrain ({})",
                        g.terrain.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                )
            })?;
            (w + sw * (directions as f64 - 1.0), a, t.to_string())
        }
        None => {
            let w = args.get("width").and_then(Value::as_f64).ok_or_else(|| {
                super::bad("battle needs terrain (a key of common/terrain) or width")
            })?;
            (w, 0.0, "given width".to_string())
        }
    };
    let mut att_mult = (1.0 + terrain_attack) * (1.0 + att.planning) * (1.0 + att.attack);
    if terrain_attack != 0.0 {
        named.push(format!("terrain {terrain} attack {terrain_attack:+}"));
    }
    match args.get("river").and_then(Value::as_str) {
        None | Some("none") => {}
        Some(r) => {
            let key = if r == "large" {
                "NMilitary.RIVER_CROSSING_PENALTY_LARGE"
            } else {
                "NMilitary.RIVER_CROSSING_PENALTY"
            };
            let v = g.defines.num(key).ok_or_else(|| {
                Error::new("unknown_define", format!("the loaded defines lack {key}"))
            })?;
            att_mult *= 1.0 + v;
            named.push(format!("river {r} {v:+} ({key})"));
        }
    }
    if let Some(level) = args
        .get("fort")
        .and_then(Value::as_f64)
        .filter(|l| *l > 0.0)
    {
        let key = "NMilitary.BASE_FORT_PENALTY";
        let v = g.defines.num(key).ok_or_else(|| {
            Error::new("unknown_define", format!("the loaded defines lack {key}"))
        })?;
        att_mult *= (1.0 + v * level).max(0.0);
        named.push(format!("fort {level} x {v} ({key})"));
    }
    let def_mult_att = (1.0 + def.planning) * (1.0 + def.attack);
    let hours = args
        .get("hours")
        .and_then(Value::as_u64)
        .unwrap_or(168)
        .clamp(1, 24 * 60) as usize;
    let mk = |s: &SideSpec| -> Result<Vec<Unit>> {
        let u = unit_of(g, &s.q, s.strength, s.org)?;
        Ok(vec![u; s.n])
    };
    let (au, du) = (mk(&att)?, mk(&def)?);
    let ic = |s: &SideSpec| -> Result<Vec<f64>> { Ok(vec![compute(g, &s.q)?.0.ic; s.n]) };
    let (aic, dic) = (ic(&att)?, ic(&def)?);
    let a_side = Side {
        units: au.clone(),
        attack_mult: att_mult,
        defence_mult: 1.0 + att.defence,
        join_hour: Vec::new(),
    };
    let d_side = Side {
        units: du.clone(),
        attack_mult: def_mult_att,
        defence_mult: 1.0 + def.defence,
        join_hour: Vec::new(),
    };
    let setup = Setup {
        width,
        directions,
        hours,
    };
    let out = combat::run(&rules, &setup, &a_side, &d_side);
    let ans = answer(
        &rules,
        &setup,
        &out,
        &att.label,
        &def.label,
        [&au, &du],
        [&aic, &dic],
    );
    let mut m = Map::new();
    m.insert("op".into(), json!("battle"));
    for (k, v) in ans {
        m.insert(k, v);
    }
    let mut unc = vec![
        format!("expected values (model {MODEL}); {SWITCHES}"),
        NOT_MODELLED.to_string(),
    ];
    if !named.is_empty() {
        unc.push(format!("applied: {}", named.join(", ")));
    }
    if let Some(run) = host.run_dir() {
        let s = super::check::suspects(&run);
        if !s.is_empty() {
            unc.push(format!(
                "SUSPECT mechanics (model health): {}",
                s.join(", ")
            ));
        }
    }
    m.insert("uncertainty".into(), json!(unc.join("; ")));
    m.insert("provenance".into(), json!(super::provenance(g, MODEL)));
    let mut h = Sha256::new();
    h.update(MODEL.as_bytes());
    h.update(serde_json::to_string(&Value::Object(args.clone())).unwrap_or_default());
    for (k, x) in &g.hashes {
        h.update(k.as_bytes());
        h.update(x.as_bytes());
    }
    m.insert(
        "record".into(),
        json!(format!("b-{}", &super::content::hex(&h.finalize())[..12])),
    );
    if args.get("detail").and_then(Value::as_bool).unwrap_or(false) {
        m.insert(
            "hours".into(),
            json!(out
                .hours
                .iter()
                .map(
                    |h| json!({"org_taken": h.org_taken, "str_taken": h.str_taken,
                    "org_sd": [h.org_var[0].sqrt(), h.org_var[1].sqrt()],
                    "line": h.line, "line_width": h.line_width})
                )
                .collect::<Vec<_>>()),
        );
    }
    Ok(Value::Object(m))
}

/// The result and losses lines (and the first hour's rates the check scores).
pub fn answer(
    rules: &Rules,
    setup: &Setup,
    out: &Outcome,
    att: &str,
    def: &str,
    start: [&Vec<Unit>; 2],
    ic: [&Vec<f64>; 2],
) -> Vec<(String, Value)> {
    let names = ["attacker", "defender"];
    let result = match (out.winner, out.end_hour) {
        (Some(w), Some(h)) => format!(
            "{} wins: the {} is out at hour {h} | {att} against {def}, width {}",
            names[w],
            names[1 - w],
            fmt(setup.width)
        ),
        _ => format!(
            "no side is out within {} h | {att} against {def}, width {}",
            setup.hours,
            fmt(setup.width)
        ),
    };
    let side = |i: usize| {
        let hp: f64 = start[i].iter().map(|u| u.strength).sum();
        let left: f64 = out.units[i].iter().map(|u| u.strength).sum();
        let org: f64 = start[i].iter().map(|u| u.org).sum::<f64>()
            - out.units[i].iter().map(|u| u.org).sum::<f64>();
        format!(
            "{} HP {} of {} lost ({}%), organisation {} lost, IC {}",
            names[i],
            fmt((hp - left).max(0.0)),
            fmt(hp),
            fmt(if hp > 0.0 {
                100.0 * (hp - left).max(0.0) / hp
            } else {
                0.0
            }),
            fmt(org.max(0.0)),
            thousands(ic_lost(rules, start[i], &out.units[i], ic[i]))
        )
    };
    let first = out.hours.first().cloned().unwrap_or_default();
    let rate = format!(
        "hour 1: attacker takes org {} (sd {}) and HP {}; defender takes org {} (sd {}) and HP {}",
        fmt(first.org_taken[0]),
        fmt(first.org_var[0].sqrt()),
        fmt(first.str_taken[0]),
        fmt(first.org_taken[1]),
        fmt(first.org_var[1].sqrt()),
        fmt(first.str_taken[1])
    );
    vec![
        ("result".into(), json!(result)),
        ("losses".into(), json!(format!("{}; {}", side(0), side(1)))),
        ("rates".into(), json!(rate)),
    ]
}
