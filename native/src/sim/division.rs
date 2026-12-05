//! Division statistics from a template, the port of scripts/hoi4facts/divstats.py (its test
//! oracle) with two changes: the weights of the best battalion against the division average for
//! armour and piercing are the defines `NMilitary.ARMOR_VS_AVERAGE` / `PEN_VS_AVERAGE` read at
//! run time (divstats types 0.3 and 0.4), and manpower, training days and IC are added.
//!
//! A battalion's stat is the sum over its needed equipment of that equipment's per-piece stat
//! (not times the count) x (1 + the sub-unit's own factor) x (1 + technology and doctrine factors
//! on the sub-unit or its categories). The division sums attack, defence, breakthrough and HP;
//! organisation is the mean over every sub-unit; armour and hardness use the line battalions,
//! piercing every sub-unit (sim-1205/SPEC-LAND-COMBAT Part D; which members enter max and mean
//! is EXPERIMENTS E15).
use super::units::{stat, Blocks, Data, Stats, SUMMED};
use std::collections::BTreeMap;

/// What a battalion's archetype is equipped with: a file equipment key, or a design's stats.
#[derive(Clone, Debug)]
pub enum Pick {
    Key(String),
    Design { stats: Stats, cost: Option<f64> },
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub unit: String,
    pub support: bool,
    pub stats: BTreeMap<&'static str, f64>,
    pub max_strength: f64,
    pub max_organisation: f64,
    pub width: f64,
    pub speed: f64,
    pub supply: f64,
    pub supply_factor: f64,
    pub fuel: f64,
    pub fuel_factor: f64,
    pub affects_speed: bool,
    pub manpower: f64,
    pub training: f64,
    pub ic: f64,
    pub unknown_ic: Vec<String>,
    pub equipment: Vec<String>,
    pub need: Vec<(String, f64)>,
}

/// Weights of the best battalion against the mean; from the defines.
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    pub armour: f64,
    pub piercing: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Division {
    pub width: f64,
    pub hp: f64,
    pub organisation: f64,
    pub soft_attack: f64,
    pub hard_attack: f64,
    pub air_attack: f64,
    pub defense: f64,
    pub breakthrough: f64,
    pub armor: f64,
    pub piercing: f64,
    pub hardness: f64,
    pub speed: f64,
    pub supply: f64,
    pub fuel: f64,
    pub manpower: f64,
    pub training_days: f64,
    pub ic: f64,
    pub equipment_need: BTreeMap<String, f64>,
    /// Archetypes with no build_cost_ic in the files (their IC is left out).
    pub unknown_ic: Vec<String>,
}

/// Python's round(x, n): the correctly rounded decimal of the binary value.
pub fn round(x: f64, n: usize) -> f64 {
    format!("{x:.n$}").parse().unwrap_or(x)
}

fn pick_for<'a>(
    data: &'a Data,
    eq: &'a BTreeMap<String, Pick>,
    need: &'a str,
) -> (&'a str, Option<&'a Pick>) {
    let arch = data.archetype(need);
    (arch, eq.get(arch).or_else(|| eq.get(need)))
}

pub fn battalion(
    data: &Data,
    unit: &str,
    eq: &BTreeMap<String, Pick>,
    mods: &Blocks,
) -> Option<Row> {
    let u = data.units.get(unit)?;
    let mut pct = Stats::new();
    let mut flat = Stats::new();
    for (target, st) in mods {
        if target == unit || u.categories.contains(target) {
            for (s, x) in st {
                let t = if s == "max_organisation" {
                    &mut flat
                } else {
                    &mut pct
                };
                let old = stat(t, s).unwrap_or(0.0);
                match t.iter_mut().find(|(n, _)| n == s) {
                    Some(e) => e.1 = old + x,
                    None => t.push((s.clone(), old + x)),
                }
            }
        }
    }
    let p = |s: &str| stat(&pct, s).unwrap_or(0.0);
    let keys: [&'static str; 8] = [
        "soft_attack",
        "hard_attack",
        "air_attack",
        "defense",
        "breakthrough",
        "ap_attack",
        "armor_value",
        "hardness",
    ];
    let mut out: BTreeMap<&'static str, f64> = keys.iter().map(|k| (*k, 0.0)).collect();
    let mut used = Vec::new();
    let mut ic = 0.0;
    let mut unknown_ic = Vec::new();
    for (need, amount) in &u.need {
        let (arch, pick) = pick_for(data, eq, need);
        let (st, cost) = match pick {
            Some(Pick::Design { stats, cost }) => {
                used.push(format!("{arch}=design"));
                (stats.clone(), *cost)
            }
            Some(Pick::Key(k)) => {
                used.push(format!("{arch}={k}"));
                (data.base_stats(k), data.cost(k))
            }
            None => {
                used.push(format!("{arch}={need}"));
                (data.base_stats(need), data.cost(need))
            }
        };
        for s in SUMMED.iter().chain(["ap_attack"].iter()) {
            *out.get_mut(s).unwrap() += stat(&st, s).unwrap_or(0.0);
        }
        for s in ["armor_value", "hardness"] {
            let v = out[s].max(stat(&st, s).unwrap_or(0.0));
            out.insert(s, v);
        }
        match cost {
            Some(c) => ic += c * amount,
            None if *amount > 0.0 => unknown_ic.push(arch.to_string()),
            None => {}
        }
    }
    for s in SUMMED.iter().chain(["ap_attack", "armor_value"].iter()) {
        let k = (1.0 + stat(&u.factors, s).unwrap_or(0.0)) * (1.0 + p(s));
        *out.get_mut(s).unwrap() *= k;
    }
    let (speed, supply, supply_factor, fuel, fuel_factor) = logistic(data, unit, eq, &pct);
    Some(Row {
        unit: unit.to_string(),
        support: u.support,
        stats: out,
        max_strength: u.max_strength * (1.0 + p("max_strength")),
        max_organisation: u.max_organisation * (1.0 + p("max_organisation_factor"))
            + stat(&flat, "max_organisation").unwrap_or(0.0),
        width: if u.support { 0.0 } else { u.width },
        speed,
        supply,
        supply_factor,
        fuel,
        fuel_factor,
        affects_speed: u.affects_speed,
        manpower: u.manpower,
        training: u.training,
        ic,
        unknown_ic,
        equipment: used,
        need: u.need.clone(),
    })
}

fn logistic(
    data: &Data,
    unit: &str,
    eq: &BTreeMap<String, Pick>,
    pct: &Stats,
) -> (f64, f64, f64, f64, f64) {
    let u = &data.units[unit];
    let lg_of = |pick: Option<&Pick>, key: &str| -> Stats {
        match pick {
            Some(Pick::Design { stats, .. }) => stats.clone(),
            Some(Pick::Key(k)) => data.base_logistic(k),
            None => data.base_logistic(key),
        }
    };
    let mut speeds: Vec<(String, f64)> = Vec::new();
    let mut fuel = 0.0;
    for (need, amount) in &u.need {
        let (arch, pick) = pick_for(data, eq, need);
        let lg = lg_of(pick, need);
        if let Some(s) = stat(&lg, "maximum_speed").filter(|s| *s != 0.0) {
            match speeds.iter_mut().find(|(a, _)| a == arch) {
                Some(e) => e.1 = s,
                None => speeds.push((arch.to_string(), s)),
            }
        }
        if *amount != 0.0 {
            fuel += stat(&lg, "fuel_consumption").unwrap_or(0.0);
        }
    }
    let own = |s: &str| stat(&u.logistic, s);
    fuel *= own("own_equipment_fuel_consumption_mult").unwrap_or(1.0);
    let slowest = speeds.iter().map(|x| x.1).reduce(f64::min).unwrap_or(0.0);
    let base = match &u.transport {
        Some(tr) => {
            let (_, pick) = pick_for(data, eq, tr);
            stat(&lg_of(pick, tr), "maximum_speed")
                .filter(|s| *s != 0.0)
                .unwrap_or(slowest)
        }
        None => slowest,
    };
    let p = |s: &str| stat(pct, s).unwrap_or(0.0);
    let speed = base * (1.0 + own("maximum_speed").unwrap_or(0.0) + p("maximum_speed"));
    let supply = (own("supply_consumption").unwrap_or(0.0) + p("supply_consumption")).max(0.0);
    let supply_factor =
        own("supply_consumption_factor").unwrap_or(0.0) + p("supply_consumption_factor");
    let fuel_factor = own("fuel_consumption_factor").unwrap_or(0.0) + p("fuel_consumption_factor");
    (speed, supply, supply_factor, fuel, fuel_factor)
}

fn sum(it: impl Iterator<Item = f64>) -> f64 {
    it.fold(0.0, |a, b| a + b)
}

fn best_and_mean(v: &[f64], w: f64) -> f64 {
    let max = v.iter().copied().reduce(f64::max).unwrap_or(0.0);
    let mean = sum(v.iter().copied()) / v.len() as f64;
    w * max + (1.0 - w) * mean
}

/// The division view's numbers for battalions (repeats count) and support companies; None
/// names the first sub-unit the files do not define.
pub fn division(
    data: &Data,
    battalions: &[String],
    support: &[String],
    eq: &BTreeMap<String, Pick>,
    mods: &Blocks,
    w: Weights,
) -> Result<(Division, Vec<Row>), String> {
    let mut rows = Vec::new();
    for b in battalions.iter().chain(support.iter()) {
        rows.push(battalion(data, b, eq, mods).ok_or_else(|| b.clone())?);
    }
    if rows.is_empty() {
        return Ok((Division::default(), rows));
    }
    let line: Vec<&Row> = rows.iter().filter(|r| !r.support).collect();
    let members: Vec<&Row> = if line.is_empty() {
        rows.iter().collect()
    } else {
        line
    };
    let s = |k: &str| round(sum(rows.iter().map(|r| r.stats[k])), 1);
    let arm: Vec<f64> = members.iter().map(|r| r.stats["armor_value"]).collect();
    let prc: Vec<f64> = rows.iter().map(|r| r.stats["ap_attack"]).collect();
    let hard: Vec<f64> = members.iter().map(|r| r.stats["hardness"]).collect();
    let sp: Vec<f64> = rows
        .iter()
        .filter(|r| r.speed != 0.0 && r.affects_speed)
        .map(|r| r.speed)
        .collect();
    let mut need: BTreeMap<String, f64> = BTreeMap::new();
    let mut unknown_ic: Vec<String> = Vec::new();
    for r in &rows {
        for (k, n) in &r.need {
            *need.entry(data.archetype(k).to_string()).or_default() += n;
        }
        for a in &r.unknown_ic {
            if !unknown_ic.contains(a) {
                unknown_ic.push(a.clone());
            }
        }
    }
    let d = Division {
        soft_attack: s("soft_attack"),
        hard_attack: s("hard_attack"),
        air_attack: s("air_attack"),
        defense: s("defense"),
        breakthrough: s("breakthrough"),
        hp: round(sum(rows.iter().map(|r| r.max_strength)), 1),
        organisation: round(
            sum(rows.iter().map(|r| r.max_organisation)) / rows.len() as f64,
            1,
        ),
        width: round(sum(rows.iter().map(|r| r.width)), 1),
        armor: round(best_and_mean(&arm, w.armour), 1),
        piercing: round(best_and_mean(&prc, w.piercing), 1),
        hardness: round(sum(hard.iter().copied()) / hard.len() as f64, 3),
        speed: sp
            .iter()
            .copied()
            .reduce(f64::min)
            .map_or(0.0, |x| round(x, 2)),
        supply: round(
            sum(rows.iter().map(|r| r.supply))
                * (1.0 + sum(rows.iter().map(|r| r.supply_factor))).max(0.0),
            3,
        ),
        fuel: round(
            sum(rows.iter().map(|r| r.fuel))
                * (1.0 + sum(rows.iter().map(|r| r.fuel_factor))).max(0.0),
            3,
        ),
        manpower: sum(rows.iter().map(|r| r.manpower)),
        training_days: rows.iter().map(|r| r.training).fold(0.0, f64::max),
        ic: round(sum(rows.iter().map(|r| r.ic)), 1),
        equipment_need: need,
        unknown_ic,
    };
    Ok((d, rows))
}

/// The piercing tier: the damage share an attack with `piercing` keeps against `armour`, from
/// `NMilitary.PIERCING_THRESHOLDS` (descending ratios) and `PIERCING_THRESHOLD_DAMAGE_VALUES`.
/// Armour 0 always takes full damage (the defines' own comment).
pub fn pierce_tier(piercing: f64, armour: f64, thresholds: &[f64], values: &[f64]) -> f64 {
    if armour <= 0.0 {
        return 1.0;
    }
    let ratio = piercing / armour;
    for (t, v) in thresholds.iter().zip(values) {
        if ratio >= *t {
            return *v;
        }
    }
    values.last().copied().unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::units::{Equipment, Unit};

    fn unit(
        width: f64,
        need: &str,
        n: f64,
        hp: f64,
        org: f64,
        cats: &[&str],
        support: bool,
    ) -> Unit {
        Unit {
            width,
            support,
            need: vec![(need.into(), n)],
            max_strength: hp,
            max_organisation: org,
            categories: cats.iter().map(|c| c.to_string()).collect(),
            affects_speed: true,
            ..Default::default()
        }
    }

    fn eqp(st: &[(&str, f64)], cost: f64) -> Equipment {
        Equipment {
            stats: st.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            cost: Some(cost),
            is_archetype: true,
            ..Default::default()
        }
    }

    /// The synthetic data of tests/test_divstats.py, so both oracles agree on the same numbers.
    fn synthetic() -> Data {
        let mut d = Data::default();
        d.units.insert(
            "inf".into(),
            unit(
                2.0,
                "rifle",
                100.0,
                25.0,
                60.0,
                &["category_light_infantry"],
                false,
            ),
        );
        d.units.insert(
            "gun".into(),
            unit(
                3.0,
                "cannon",
                24.0,
                1.6,
                0.0,
                &["category_artillery"],
                false,
            ),
        );
        let mut sup = unit(0.0, "cannon", 12.0, 0.2, 0.0, &["category_artillery"], true);
        sup.factors = vec![("soft_attack".into(), -0.5)];
        d.units.insert("sup_gun".into(), sup);
        d.units.insert(
            "tank".into(),
            unit(2.0, "chassis", 60.0, 2.0, 10.0, &[], false),
        );
        d.equipment.insert(
            "rifle".into(),
            eqp(
                &[
                    ("soft_attack", 6.0),
                    ("defense", 22.0),
                    ("breakthrough", 3.0),
                    ("ap_attack", 4.0),
                ],
                0.5,
            ),
        );
        d.equipment.insert(
            "cannon".into(),
            eqp(
                &[
                    ("soft_attack", 26.0),
                    ("breakthrough", 10.0),
                    ("defense", 11.0),
                    ("ap_attack", 5.0),
                ],
                3.5,
            ),
        );
        d.equipment.insert(
            "chassis".into(),
            eqp(&[("armor_value", 20.0), ("hardness", 0.8)], 8.0),
        );
        d.techs.insert(
            "t".into(),
            vec![(
                "category_artillery".into(),
                vec![("soft_attack".into(), 0.1)],
            )],
        );
        d
    }

    const W: Weights = Weights {
        armour: 0.4,
        piercing: 0.4,
    };

    fn names(n: &[(&str, usize)]) -> Vec<String> {
        n.iter()
            .flat_map(|(k, c)| std::iter::repeat_n(k.to_string(), *c))
            .collect()
    }

    #[test]
    fn battalions_sum_and_factors_apply_as_divstats() {
        let d = synthetic();
        let mods = d.factors(&["t".to_string()].into_iter().collect(), &[], &[], false);
        let (out, _) = division(
            &d,
            &names(&[("inf", 9), ("gun", 1)]),
            &names(&[("sup_gun", 1)]),
            &BTreeMap::new(),
            &mods,
            W,
        )
        .unwrap();
        // tests/test_divstats.py: 9 x 6 + 26 x 1.1 + 26 x 0.5 x 1.1
        assert_eq!(out.soft_attack, round(54.0 + 28.6 + 14.3, 1));
        assert_eq!(out.width, 21.0);
        assert_eq!(out.hp, 226.8);
        assert_eq!(out.breakthrough, 47.0);
        assert_eq!(out.manpower, 0.0);
        assert_eq!(out.ic, round(9.0 * 50.0 + 24.0 * 3.5 + 12.0 * 3.5, 1));
        assert_eq!(out.equipment_need["rifle"], 900.0);
    }

    #[test]
    fn armour_and_piercing_take_the_defines_weights() {
        let d = synthetic();
        // one tank battalion (armour 20) and one infantry (0): the spec's example shape
        let (a, _) = division(
            &d,
            &names(&[("tank", 1), ("inf", 1)]),
            &[],
            &BTreeMap::new(),
            &vec![],
            W,
        )
        .unwrap();
        assert_eq!(a.armor, round(0.4 * 20.0 + 0.6 * 10.0, 1));
        // a mod's own weight changes the answer: nothing is typed in
        let w3 = Weights {
            armour: 0.3,
            piercing: 0.4,
        };
        let (b, _) = division(
            &d,
            &names(&[("tank", 1), ("inf", 1)]),
            &[],
            &BTreeMap::new(),
            &vec![],
            w3,
        )
        .unwrap();
        assert_eq!(b.armor, round(0.3 * 20.0 + 0.7 * 10.0, 1));
        // piercing over every sub-unit: 4 (rifle) and 0 (chassis)
        assert_eq!(a.piercing, round(0.4 * 4.0 + 0.6 * 2.0, 1));
        // SPEC-LAND-COMBAT Part D: armour 70 and 0 give 49 at 0.4
        assert_eq!(best_and_mean(&[70.0, 0.0], 0.4), 49.0);
    }

    #[test]
    fn the_piercing_tier_is_a_step_function_of_the_defines() {
        let t = [1.0, 0.75, 0.5, 0.0];
        let v = [1.0, 0.8, 0.65, 0.5];
        assert_eq!(pierce_tier(5.0, 0.0, &t, &v), 1.0);
        assert_eq!(pierce_tier(42.0, 42.0, &t, &v), 1.0);
        assert_eq!(pierce_tier(32.0, 42.0, &t, &v), 0.8);
        assert_eq!(pierce_tier(21.0, 42.0, &t, &v), 0.65);
        assert_eq!(pierce_tier(5.0, 42.0, &t, &v), 0.5);
    }

    #[test]
    fn an_unknown_sub_unit_is_named() {
        let d = synthetic();
        let e = division(
            &d,
            &names(&[("nope", 1)]),
            &[],
            &BTreeMap::new(),
            &vec![],
            W,
        )
        .unwrap_err();
        assert_eq!(e, "nope");
    }
}
