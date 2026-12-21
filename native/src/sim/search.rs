//! `hoi4_sim op=search` (DESIGN 3.3; build step 5 brought forward, expected values only): the
//! template whose width and composition fit a stated operation, CHOSEN by computation.
//!
//! The operation: an enemy (a template of the files or the SEEN store: FAIR), a terrain mix of the
//! loaded common/terrain (each terrain's own combat width), our role (attack or defend) and
//! constraints. The space: every layout of one or two line battalion types our technologies
//! unlock (with their equipment enabled), within the designer's columns and rows
//! (NMilitary.MAX_DIVISION_BRIGADE_WIDTH x _HEIGHT, a column holds one sub-unit group), then
//! support companies added greedily (up to MAX_DIVISION_SUPPORT_WIDTH x _HEIGHT) by the gain they
//! buy per IC.
//!
//! The score of a layout on a terrain: the battle width of that terrain filled by as many of the
//! layout as the line takes (the width fill and over-width rules of combat.rs), against the enemy
//! template filling the same width, both with one line of reserves; over `hours` in expected
//! values, R = (the share of the enemy line's organisation lost) / (the share of ours lost). The
//! cost: the IC of the divisions that fill that frontage. Over the mix both are weighted by the
//! terrain shares. Every layout is screened on its first hour; the best `SCREEN` run the full
//! horizon; the answer is the Pareto frontier of (frontage IC, R).
use super::battle;
use super::combat::{self, Rules, Setup, Side, Unit};
use super::{compute, fmt, resolve, seen, thousands, Game, Question};
use crate::error::{Error, Result};
use crate::testplan::Host;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Layouts screened on the full horizon after the first-hour screen.
pub const SCREEN: usize = 40;
/// Layouts whose support companies are searched.
pub const SUPPORTED: usize = 10;
/// Enumeration stops here (named in the answer when reached).
pub const MAX_LAYOUTS: usize = 200_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub battalions: Vec<(String, usize)>,
    pub support: Vec<String>,
    pub width: f64,
    pub ic_div: f64,
    pub r: f64,
    pub frontage_ic: f64,
    /// divisions in the line per terrain
    pub line: Vec<(String, usize)>,
    pub manpower: f64,
    pub supply: f64,
}

impl Candidate {
    pub fn layout(&self) -> Value {
        let regs: Map<String, Value> = self
            .battalions
            .iter()
            .map(|(k, n)| (k.clone(), json!(n)))
            .collect();
        json!({"regiments": regs, "support": self.support})
    }

    pub fn label(&self) -> String {
        let mut s = self
            .battalions
            .iter()
            .map(|(k, n)| format!("{n} {k}"))
            .collect::<Vec<_>>()
            .join(" + ");
        if !self.support.is_empty() {
            s.push_str(&format!(" | {}", self.support.join(", ")));
        }
        format!("{s} (w{})", fmt(self.width))
    }
}

/// The operation a layout is scored for.
pub struct Operation<'a> {
    pub rules: &'a Rules,
    pub enemy: Unit,
    /// (terrain key, share, battle width, the attacker's terrain attack)
    pub terrain: Vec<(String, f64, f64, f64)>,
    pub attack: bool,
    pub hours: usize,
}

/// How many of a width fill one line (the fill rule of combat.rs), plus a full line of reserves.
fn copies(width: f64, w: f64) -> usize {
    if w <= 0.0 {
        return 1;
    }
    ((width / w).ceil() as usize + 1).clamp(1, 60) * 2
}

/// R and the frontage IC of one division layout on the operation; pure.
pub fn score(
    op: &Operation,
    u: &Unit,
    ic_div: f64,
    hours: usize,
) -> (f64, f64, Vec<(String, usize)>) {
    let (mut r, mut ic, mut line) = (0.0, 0.0, Vec::new());
    for (key, share, width, t_attack) in &op.terrain {
        let ours = vec![u.clone(); copies(*width, u.width)];
        let theirs = vec![op.enemy.clone(); copies(*width, op.enemy.width)];
        let (mine, other) = (
            Side {
                units: ours,
                attack_mult: if op.attack { 1.0 + t_attack } else { 1.0 },
                defence_mult: 1.0,
            },
            Side {
                units: theirs,
                attack_mult: if op.attack { 1.0 } else { 1.0 + t_attack },
                defence_mult: 1.0,
            },
        );
        let setup = Setup {
            width: *width,
            directions: 1,
            hours,
        };
        let out = if op.attack {
            combat::run(op.rules, &setup, &mine, &other)
        } else {
            combat::run(op.rules, &setup, &other, &mine)
        };
        let (me, them) = if op.attack { (0, 1) } else { (1, 0) };
        let first = out.hours.first().cloned().unwrap_or_default();
        let cap = |s: usize, unit: &Unit| first.line[s] as f64 * unit.org_max.max(1e-9);
        let (o, _, _, _) = battle::totals(&out.hours, out.hours.len());
        let lost_them = o[them] / cap(them, &op.enemy);
        let lost_me = (o[me] / cap(me, u)).max(1e-9);
        r += share * (lost_them / lost_me);
        ic += share * first.line[me] as f64 * ic_div;
        line.push((key.clone(), first.line[me]));
    }
    (r, ic, line)
}

/// Pareto frontier over (frontage IC lower, R higher); pure. Sorted by IC.
pub fn frontier(c: &[Candidate]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = c
        .iter()
        .filter(|a| {
            !c.iter().any(|b| {
                b.frontage_ic <= a.frontage_ic + 1e-9
                    && b.r >= a.r - 1e-12
                    && (b.frontage_ic < a.frontage_ic - 1e-9 || b.r > a.r + 1e-12)
            })
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| {
        a.frontage_ic
            .total_cmp(&b.frontage_ic)
            .then(b.r.total_cmp(&a.r))
            .then(a.label().cmp(&b.label()))
    });
    out.dedup_by(|a, b| a.label() == b.label());
    out
}

/// The constraints of the search.
#[derive(Clone, Debug, Default)]
pub struct Limits {
    pub width: Option<(f64, f64)>,
    pub max_ic: Option<f64>,
    pub supply_max: Option<f64>,
    pub units: Option<Vec<String>>,
}

fn evaluate(
    g: &Game,
    base: &Question,
    op: &Operation,
    bats: &[(String, usize)],
    support: &[String],
    hours: usize,
) -> Option<Candidate> {
    let mut q = base.clone();
    q.battalions = bats
        .iter()
        .flat_map(|(k, n)| std::iter::repeat_n(k.clone(), *n))
        .collect();
    q.support = support.to_vec();
    let (d, _, _) = compute(g, &q).ok()?;
    let u = battle::unit_of(g, &q, 1.0, 1.0).ok()?;
    let (r, frontage_ic, line) = score(op, &u, d.ic, hours);
    Some(Candidate {
        battalions: bats.to_vec(),
        support: support.to_vec(),
        width: d.width,
        ic_div: d.ic,
        r,
        frontage_ic,
        line,
        manpower: d.manpower,
        supply: d.supply,
    })
}

/// The search; pure on its inputs. Returns (frontier, evaluated, notes).
pub fn search(
    g: &Game,
    base: &Question,
    op: &Operation,
    limits: &Limits,
) -> (Vec<Candidate>, usize, Vec<String>) {
    let mut notes = Vec::new();
    let d = &g.defines;
    let cols = d.num("NMilitary.MAX_DIVISION_BRIGADE_WIDTH");
    let rows = d.num("NMilitary.MAX_DIVISION_BRIGADE_HEIGHT");
    let (Some(cols), Some(rows)) = (cols, rows) else {
        notes.push("unknown_define NMilitary.MAX_DIVISION_BRIGADE_WIDTH / _HEIGHT".into());
        return (Vec::new(), 0, notes);
    };
    let (cols, rows) = (cols as usize, rows as usize);
    let sup_max = d
        .num("NMilitary.MAX_DIVISION_SUPPORT_WIDTH")
        .zip(d.num("NMilitary.MAX_DIVISION_SUPPORT_HEIGHT"))
        .map(|(a, b)| (a * b) as usize);
    // an army headquarters' sub-unit (allow_in_non_army_hq = no) never enters an ordinary template
    let enabled = |unit: &str| {
        g.data.units.get(unit).is_some_and(|u| {
            !u.hq_only
                && !u.need.is_empty()
                && u.need.iter().all(|(need, _)| {
                    let arch = g.data.archetype(need);
                    base.equipment.contains_key(arch)
                        || base.held_designs.contains_key(arch)
                        || g.data.newest(arch, &base.techs).is_some()
                })
        })
    };
    let pool: Vec<(&String, &super::units::Unit)> = g
        .data
        .units
        .iter()
        .filter(|(k, _)| {
            g.data.unit_unlocked(k, &base.techs)
                && enabled(k)
                && limits
                    .units
                    .as_ref()
                    .is_none_or(|l| l.iter().any(|x| x == *k))
        })
        .collect();
    let line_units: Vec<(&String, &super::units::Unit)> = pool
        .iter()
        .filter(|(_, u)| !u.support && u.width > 0.0)
        .copied()
        .collect();
    let support_units: Vec<&String> = pool
        .iter()
        .filter(|(_, u)| u.support)
        .map(|(k, _)| *k)
        .collect();
    // columns a layout needs: per group, ceil(battalions / rows)
    let fits = |parts: &[(usize, usize)]| {
        let mut by_group: BTreeMap<&str, usize> = BTreeMap::new();
        for (i, n) in parts {
            *by_group.entry(line_units[*i].1.group.as_str()).or_default() += n;
        }
        by_group.values().map(|n| n.div_ceil(rows)).sum::<usize>() <= cols
    };
    let width_ok = |parts: &[(usize, usize)]| {
        let w: f64 = parts
            .iter()
            .map(|(i, n)| line_units[*i].1.width * *n as f64)
            .sum();
        limits
            .width
            .is_none_or(|(lo, hi)| w >= lo - 1e-9 && w <= hi + 1e-9)
    };
    let max_n = cols * rows;
    let mut layouts: Vec<Vec<(usize, usize)>> = Vec::new();
    'outer: for a in 0..line_units.len() {
        for na in 1..=max_n {
            let p = vec![(a, na)];
            if fits(&p) && width_ok(&p) {
                layouts.push(p);
            }
            for b in a + 1..line_units.len() {
                for nb in 1..=max_n - na {
                    let p = vec![(a, na), (b, nb)];
                    if !fits(&p) {
                        break;
                    }
                    if width_ok(&p) {
                        layouts.push(p);
                    }
                    if layouts.len() >= MAX_LAYOUTS {
                        notes.push(format!("enumeration cut at {MAX_LAYOUTS} layouts"));
                        break 'outer;
                    }
                }
            }
        }
    }
    let to_bats = |p: &[(usize, usize)]| -> Vec<(String, usize)> {
        p.iter()
            .map(|(i, n)| (line_units[*i].0.clone(), *n))
            .collect()
    };
    let within = |c: &Candidate| {
        limits.max_ic.is_none_or(|m| c.ic_div <= m + 1e-9)
            && limits.supply_max.is_none_or(|m| c.supply <= m + 1e-9)
    };
    // screen on the first hour
    let mut screened: Vec<Candidate> = layouts
        .iter()
        .filter_map(|p| evaluate(g, base, op, &to_bats(p), &[], 1))
        .filter(within)
        .collect();
    let evaluated = screened.len();
    screened.sort_by(|a, b| b.r.total_cmp(&a.r).then(a.label().cmp(&b.label())));
    screened.truncate(SCREEN);
    let mut full: Vec<Candidate> = screened
        .iter()
        .filter_map(|c| evaluate(g, base, op, &c.battalions, &[], op.hours))
        .collect();
    full.sort_by(|a, b| b.r.total_cmp(&a.r).then(a.label().cmp(&b.label())));
    // support companies, greedily by R gained per IC
    let mut all = full.clone();
    for c in full.iter().take(SUPPORTED) {
        let mut cur = c.clone();
        loop {
            if sup_max.is_some_and(|m| cur.support.len() >= m) {
                break;
            }
            let mut best: Option<(f64, Candidate)> = None;
            for s in &support_units {
                if cur.support.contains(s) {
                    continue;
                }
                let mut sup = cur.support.clone();
                sup.push((*s).clone());
                let Some(n) = evaluate(g, base, op, &cur.battalions, &sup, op.hours) else {
                    continue;
                };
                if !within(&n) || n.r <= cur.r + 1e-12 {
                    continue;
                }
                let gain = (n.r - cur.r) / (n.frontage_ic - cur.frontage_ic).max(1e-6);
                if best.as_ref().is_none_or(|b| gain > b.0) {
                    best = Some((gain, n));
                }
            }
            match best {
                Some((_, n)) => {
                    all.push(n.clone());
                    cur = n;
                }
                None => break,
            }
        }
    }
    if sup_max.is_none() {
        notes.push("unknown_define NMilitary.MAX_DIVISION_SUPPORT_WIDTH / _HEIGHT: support count not capped".into());
    }
    (frontier(&all), evaluated, notes)
}

fn base_question(
    host: &dyn Host,
    g: &Game,
    args: &Map<String, Value>,
    live: bool,
) -> Result<Question> {
    let mut q = Question {
        name: "search".into(),
        country: args
            .get("country")
            .and_then(Value::as_str)
            .map(str::to_string),
        ..Default::default()
    };
    if let Some(tag) = q.country.clone() {
        super::start_of(g, &tag, &mut q);
    } else if live {
        super::held_research(host, &g.data, &mut q)?;
    }
    if let Some(t) = args.get("techs") {
        q.techs = super::strs(t).into_iter().collect();
    }
    if let Some(d) = args.get("doctrines") {
        q.doctrines = super::strs(d);
    }
    if q.techs.is_empty() {
        return Err(super::bad(
            "search needs our technologies: give country (its history start), techs, or run the game",
        ));
    }
    Ok(q)
}

/// `op: search`.
pub fn call(host: &dyn Host, g: &Game, args: &Map<String, Value>, live: bool) -> Result<Value> {
    let rules = battle::rules(g)?;
    let base = base_question(host, g, args, live)?;
    // the enemy: a file template, or the most fielded seen template that resolves
    let (enemy_q, enemy_label) = match args.get("versus") {
        Some(Value::String(s)) if s == "seen" => {
            let store = host
                .run_dir()
                .as_deref()
                .map(seen::load)
                .unwrap_or_default();
            let mut best: Option<(u64, Question, String)> = None;
            for s in store.values() {
                let mut a = Map::new();
                a.insert("country".into(), json!(s.tag));
                a.insert("state".into(), json!("start"));
                if let Ok(q) = resolve(None, g, &json!(s.template), &a, false) {
                    let w = s.divisions * s.battles.max(1);
                    if best.as_ref().is_none_or(|b| w > b.0) {
                        best = Some((
                            w,
                            q,
                            format!("{}/{} (seen, battle {})", s.tag, s.template, s.last_battle),
                        ));
                    }
                }
            }
            let b = best.ok_or_else(|| {
                Error::new("nothing_seen", "versus seen: no enemy template of our battles resolves from the files (hoi4_sim op=check feeds the store)")
            })?;
            (b.1, b.2)
        }
        Some(v) if !v["template"].is_null() => {
            let mut a = Map::new();
            if let Some(c) = v.get("country") {
                a.insert("country".into(), c.clone());
            }
            a.insert("state".into(), json!("start"));
            match resolve(None, g, &v["template"], &a, false) {
                Ok(q) => {
                    let l = format!("{} ({})", q.name, q.country.as_deref().unwrap_or("files"));
                    (q, l)
                }
                Err(e) if e.code == "template_unknown" && host.campaign() => {
                    return Err(Error::new(
                        "fair_rule_refused",
                        format!("fair.hidden_intel: in a campaign an enemy template comes only from its history files or from our battles; {}", e.message),
                    ))
                }
                Err(e) => return Err(e),
            }
        }
        _ => {
            return Err(super::bad(
                "search needs versus: \"seen\" or {template, country}",
            ))
        }
    };
    let enemy = battle::unit_of(g, &enemy_q, 1.0, 1.0)?;
    let mix: Vec<(String, f64)> = match args.get("terrain") {
        Some(Value::String(t)) => vec![(t.clone(), 1.0)],
        Some(Value::Object(o)) => o
            .iter()
            .filter_map(|(k, v)| v.as_f64().filter(|x| *x > 0.0).map(|x| (k.clone(), x)))
            .collect(),
        _ => return Err(super::bad("search needs terrain: a key or {key: share}")),
    };
    let total: f64 = mix.iter().map(|m| m.1).sum();
    let directions = args
        .get("directions")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4) as f64;
    let mut terrain = Vec::new();
    for (k, s) in &mix {
        let (w, sw, a) = g.terrain.get(k).copied().ok_or_else(|| {
            Error::new(
                "terrain_unknown",
                format!(
                    "No land terrain \"{k}\" in the loaded common/terrain ({})",
                    g.terrain.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            )
        })?;
        terrain.push((k.clone(), s / total, w + sw * (directions - 1.0), a));
    }
    let attack = args.get("role").and_then(Value::as_str) != Some("defend");
    let hours = args
        .get("hours")
        .and_then(Value::as_u64)
        .unwrap_or(72)
        .clamp(1, 720) as usize;
    let c = args.get("constraints").cloned().unwrap_or(Value::Null);
    let limits = Limits {
        width: c["width"]
            .as_array()
            .and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))),
        max_ic: c["max_ic"].as_f64(),
        supply_max: c["supply_max"].as_f64(),
        units: c["units"].as_array().map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        }),
    };
    let op = Operation {
        rules: &rules,
        enemy,
        terrain,
        attack,
        hours,
    };
    let (front, evaluated, notes) = search(g, &base, &op, &limits);
    let top = args
        .get("top")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 20) as usize;
    let incumbent = match args.get("incumbent") {
        Some(t) => {
            let q = resolve(if live { Some(host) } else { None }, g, t, args, true)?;
            let (d, _, _) = compute(g, &q)?;
            let u = battle::unit_of(g, &q, 1.0, 1.0)?;
            let (r, ic, _) = score(&op, &u, d.ic, op.hours);
            Some((q.name.clone(), r, ic, d.width))
        }
        None => None,
    };
    let best = front
        .iter()
        .max_by(|a, b| {
            a.r.total_cmp(&b.r)
                .then(b.frontage_ic.total_cmp(&a.frontage_ic))
        })
        .cloned();
    let per_ic = front
        .iter()
        .max_by(|a, b| (a.r / a.frontage_ic.max(1e-9)).total_cmp(&(b.r / b.frontage_ic.max(1e-9))))
        .cloned();
    let mix_text = op
        .terrain
        .iter()
        .map(|(k, s, w, _)| format!("{k} {}% (width {})", fmt(100.0 * s), fmt(*w)))
        .collect::<Vec<_>>()
        .join(", ");
    let result = match (&best, &per_ic) {
        (Some(b), Some(p)) => format!(
            "best: {} R {} at frontage IC {}; best per IC: {} R {} at IC {}{}",
            b.label(),
            fmt(b.r),
            thousands(b.frontage_ic),
            p.label(),
            fmt(p.r),
            thousands(p.frontage_ic),
            incumbent
                .as_ref()
                .map(|(n, r, ic, w)| format!(
                    " | incumbent {n} (w{}) R {} at IC {}",
                    fmt(*w),
                    fmt(*r),
                    thousands(*ic)
                ))
                .unwrap_or_default()
        ),
        _ => "no layout fits the constraints".to_string(),
    };
    let shown: Vec<&Candidate> = front.iter().rev().take(top).collect();
    let frontier_text = shown
        .iter()
        .map(|c| {
            format!(
                "IC {} R {} {}",
                thousands(c.frontage_ic),
                fmt(c.r),
                c.label()
            )
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let cost = best
        .as_ref()
        .map(|b| {
            format!(
                "{}: IC {}/div, manpower {}, supply {}/day; the line takes {} (XP of the edit: hoi4_template_options)",
                b.label(),
                fmt(b.ic_div),
                thousands(b.manpower),
                fmt(b.supply),
                b.line.iter().map(|(k, n)| format!("{n} on {k}")).collect::<Vec<_>>().join(", ")
            )
        })
        .unwrap_or_default();
    let mut unc = vec![
        format!(
            "{evaluated} layouts screened on hour 1, {SCREEN} run {} h; R = enemy line organisation share lost / ours, both lines filled to each terrain's width with a line of reserves; ranking in expected values only (Monte Carlo confirmation is build step 4); comparisons share the unknowns, the level does not",
            op.hours
        ),
        battle::SWITCHES.to_string(),
        battle::NOT_MODELLED.to_string(),
    ];
    unc.extend(base.sources.iter().cloned());
    unc.extend(notes);
    let mut h = Sha256::new();
    h.update(battle::MODEL.as_bytes());
    h.update(serde_json::to_string(&Value::Object(args.clone())).unwrap_or_default());
    h.update(format!("{:?}", base.techs).as_bytes());
    for (k, x) in &g.hashes {
        h.update(k.as_bytes());
        h.update(x.as_bytes());
    }
    let record = format!("s-{}", &super::content::hex(&h.finalize())[..12]);
    let mut out = json!({
        "op": "search",
        "result": result,
        "frontier": frontier_text,
        "cost": cost,
        "operation": format!("{} {enemy_label} on {mix_text}", if attack { "attack" } else { "defend against" }),
        "uncertainty": unc.join("; "),
        "provenance": super::provenance(g, battle::MODEL),
        "record": record,
        "cite": format!("templates[].why of the plan row that takes the layout: \"hoi4_sim {record}\" (the record holds the operation, the frontier and the files' hashes)"),
    });
    if let Some((n, r, ic, w)) = &incumbent {
        out["incumbent"] = json!({"template": n, "r": r, "frontage_ic": ic, "width": w});
    }
    if args.get("detail").and_then(Value::as_bool).unwrap_or(false) {
        out["candidates"] = json!(shown
            .iter()
            .map(|c| json!({"layout": c.layout(), "width": c.width, "r": c.r, "frontage_ic": c.frontage_ic,
                "ic_per_division": c.ic_div, "manpower": c.manpower, "supply": c.supply, "line": c.line}))
            .collect::<Vec<_>>());
    }
    if let Some(dir) = host.run_dir() {
        if args.get("record").and_then(Value::as_bool).unwrap_or(true) {
            super::check::append_record(
                &dir,
                &json!({"id": record, "kind": "finding", "mechanic": ["search.template"],
                "status": "predicted", "label": "reconstructed_re", "statement": out["result"],
                "provenance": {"model": battle::MODEL, "groups": g.hashes, "files": g.label,
                    "mode": if host.campaign() { "campaign" } else { "testing" }},
                "evidence": [out["frontier"], out["operation"], out["cost"]]}),
            );
        }
    }
    Ok(out)
}
