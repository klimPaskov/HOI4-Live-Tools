//! The economy read as a scoring row: at the run's first picture with an economy read and at each
//! new game month, one `economy` record with the civilian, military and naval factory counts, the
//! construction queue, the idle factories by kind, the equipment deficits by family and the
//! stockpile. It decides nothing: the loop scores the rows (factory counts against the
//! benchmarks, idle factory days, deficits), so an economic change is measured, not assumed.
use crate::exec_core::{Decision, Lane, Memory, Outcome, Picture};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

type GameHour = i64;

const ECONOMY: &str = "hoi4_economy";
/// the factory counts validated against the top bar (preferred over the economy's trigger counts)
const INDUSTRY: &str = "hoi4_industry";
/// the strategic resources per day (memory read)
const RESOURCES: &str = "hoi4_resources";

/// One `resource_need` row per strategic resource the production lines lack (available below
/// needed), for the operation layer, the planner picture and the trade decision. `states` (the
/// states that hold it within reach) is null until a state resource read is wired: never guessed.
pub fn resource_needs(hour: GameHour, resources: &Value) -> Vec<Value> {
    let (y, m) = year_month(hour);
    resources["resources"].as_array().into_iter().flatten().filter_map(|r| {
        let id = r["id"].as_str().or(r["name"].as_str())?;
        let need = r["needed_by_production"].as_f64()?;
        let have = r["available_for_production"].as_f64().unwrap_or(0.0);
        (need - have > 0.0).then(|| json!({"kind": "resource_need", "by": "pool:economy", "chose": {"id": id},
            "date": format!("{y}.{m}"), "resource": id, "deficit": need - have, "needed": need, "available": have,
            "states": Value::Null,
            "why": format!("{id}: the lines need {need:.0} a day, {have:.0} available: production output is cut")}))
    }).collect()
}

/// (year, month) of a game hour (the calendar of `plan_predicate::date_hour`: 365-day years).
pub fn year_month(hour: GameHour) -> (i64, i64) {
    const DAYS: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let days = hour.div_euclid(24);
    let year = days.div_euclid(365) - 5000;
    let mut doy = days.rem_euclid(365);
    let mut month = 1;
    for d in DAYS {
        if doy < d {
            break;
        }
        doy -= d;
        month += 1;
    }
    (year, month.min(12))
}

fn requested(l: &Value) -> i64 {
    l["factory_counters"]["requested_factories_raw_signed"]
        .as_i64()
        .unwrap_or(0)
}

/// The economy row of one picture's reads (pure). `production`: hoi4_production_lines,
/// `stockpile`: hoi4_stockpile, `construction`: hoi4_construction_queue (each may be absent).
pub fn economy_row(
    hour: GameHour,
    economy: &Value,
    production: Option<&Value>,
    stockpile: Option<&Value>,
    construction: Option<&Value>,
) -> Value {
    let c = &economy["factory_trigger_count"];
    let f = &economy["factories"];
    let civ = f["civilian"].as_i64().or(c["civilian"].as_i64());
    let mil = f["military"].as_i64().or(c["military"].as_i64());
    let dock = f["dockyards"].as_i64().or(c["naval"].as_i64());
    let lines: Vec<Value> = production
        .and_then(|p| p["lines"].as_array().cloned())
        .unwrap_or_default();
    let on = |kind: &str| {
        lines
            .iter()
            .filter(|l| l["line_kind"] == json!(kind))
            .map(requested)
            .sum::<i64>()
    };
    let idle_of = |total: Option<i64>, kind: &str| match (total, production) {
        (Some(t), Some(_)) => json!((t - on(kind)).max(0)),
        _ => Value::Null,
    };
    let mut queue: BTreeMap<String, i64> = BTreeMap::new();
    let qlines: Vec<Value> = construction
        .and_then(|q| q["lines"].as_array().cloned())
        .unwrap_or_default();
    for l in &qlines {
        let b = l["building"]["key"]
            .as_str()
            .or(l["line_kind"].as_str())
            .unwrap_or("?");
        *queue.entry(b.to_string()).or_insert(0) +=
            l["amount_raw_signed"].as_i64().unwrap_or(1).max(1);
    }
    let mut deficits = Map::new();
    let mut stock_total = 0.0;
    for r in stockpile
        .and_then(|s| s["equipment"].as_array().cloned())
        .unwrap_or_default()
    {
        let Some(a) = r["archetype"].as_str() else {
            continue;
        };
        let short = r["fielded_short"].as_f64().unwrap_or(0.0);
        let stock = r["stockpile"].as_f64().unwrap_or(0.0);
        stock_total += stock;
        if short - stock > 0.0 {
            deficits.insert(a.to_string(), json!({"short": short, "stock": stock, "deficit": short - stock,
                "per_day": r["produced_per_day"].as_f64(), "net_per_day": r["net_per_day"].as_f64()}));
        }
    }
    let (y, m) = year_month(hour);
    json!({"kind": "economy", "by": "pool:economy", "chose": {"id": "economy"},
        "date": format!("{y}.{m}"),
        "civilian": civ, "military": mil, "dockyards": dock,
        "military_lines": lines.iter().filter(|l| l["line_kind"] == json!("military")).count(),
        "idle": {"civilian": economy["civilian_factories_idle"].clone(),
                 "military": idle_of(mil, "military"), "dockyards": idle_of(dock, "naval")},
        "construction": {"projects": economy["construction_projects_queued"].clone(),
                         "civilian_on_it": economy["civilian_factories_on_construction"].clone(),
                         "by_building": queue},
        "deficits": deficits,
        "deficit_families": deficits.len(),
        "stockpile_total": stock_total,
        "why": "the economy read of the month (scored by the loop against the benchmarks)"})
}

/// Writes the economy row once a game month (and at the first picture it can).
#[derive(Default)]
pub struct EconomyLane {
    written: Option<(i64, i64)>,
}

impl Lane for EconomyLane {
    fn name(&self) -> &'static str {
        "economy"
    }
    fn sections(&self) -> &[&'static str] {
        &["production", "stockpile", "construction"]
    }
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.written != Some(year_month(pic.hour))
    }
    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        if self.written != Some(year_month(pic.hour)) {
            [ECONOMY, INDUSTRY, RESOURCES]
                .iter()
                .map(|t| (t.to_string(), json!({})))
                .collect()
        } else {
            Vec::new()
        }
    }
    fn decide(
        &mut self,
        pic: &Picture,
        _mem: &dyn Memory,
        _plan: &Value,
        _outcomes: &[Outcome],
        _broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = Decision::default();
        let now = year_month(pic.hour);
        if self.written == Some(now) {
            return d;
        }
        if let Some(e) = pic.extra(ECONOMY, &json!({})) {
            // the industry read's validated counts over the economy's trigger counts
            let mut e = e.clone();
            if let Some(f) = pic
                .extra(INDUSTRY, &json!({}))
                .map(|i| i["factories"].clone())
                .filter(|f| f.is_object())
            {
                e["factories"] = f;
            }
            d.records.push(economy_row(
                pic.hour,
                &e,
                pic.get("production"),
                pic.get("stockpile"),
                pic.get("construction"),
            ));
            if let Some(r) = pic.extra(RESOURCES, &json!({})) {
                d.records.extend(resource_needs(pic.hour, r));
            }
            self.written = Some(now);
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_month_of_an_hour_follows_the_plan_calendar() {
        let h = crate::plan_predicate::date_hour("1938.2.1").unwrap();
        assert_eq!(year_month(h), (1938, 2));
        assert_eq!(year_month(h - 1), (1938, 1));
        assert_eq!(
            year_month(crate::plan_predicate::date_hour("1939.12.31").unwrap() + 23),
            (1939, 12)
        );
    }

    #[test]
    fn the_row_counts_idle_factories_by_kind_and_deficits_by_family() {
        let economy = json!({"factory_trigger_count": {"civilian": 35, "military": 45, "naval": 10},
            "civilian_factories_idle": 0, "construction_projects_queued": 6, "civilian_factories_on_construction": 30});
        let production = json!({"lines": [
            {"line_kind": "military", "factory_counters": {"requested_factories_raw_signed": 7}},
            {"line_kind": "naval", "factory_counters": {"requested_factories_raw_signed": 4}}]});
        let stock = json!({"equipment": [
            {"archetype": "infantry_equipment", "fielded_short": 900.0, "stockpile": 100.0, "produced_per_day": 20.0},
            {"archetype": "artillery_equipment", "fielded_short": 0.0, "stockpile": 300.0}]});
        let queue = json!({"lines": [{"line_kind": "building", "building": {"key": "arms_factory"}, "amount_raw_signed": 2},
            {"line_kind": "building", "building": {"key": "arms_factory"}, "amount_raw_signed": 1}]});
        let h = crate::plan_predicate::date_hour("1943.4.17").unwrap();
        let r = economy_row(h, &economy, Some(&production), Some(&stock), Some(&queue));
        assert_eq!(r["kind"], "economy");
        assert_eq!(r["date"], "1943.4");
        assert_eq!(r["idle"]["military"], 38);
        assert_eq!(r["idle"]["dockyards"], 6);
        assert_eq!(r["construction"]["by_building"]["arms_factory"], 3);
        assert_eq!(r["deficits"]["infantry_equipment"]["deficit"], 800.0);
        assert_eq!(r["deficit_families"], 1);
        assert_eq!(r["stockpile_total"], 400.0);
        // the industry read's validated counts win
        let mut both = economy.clone();
        both["factories"] = json!({"civilian": 36, "military": 45, "dockyards": 10});
        assert_eq!(economy_row(h, &both, None, None, None)["civilian"], 36);
        let res = json!({"resources": [{"id": "steel", "needed_by_production": 90.0, "available_for_production": 60.0},
            {"id": "oil", "needed_by_production": 10.0, "available_for_production": 40.0}]});
        let n = resource_needs(h, &res);
        assert_eq!(n.len(), 1);
        assert_eq!(
            (n[0]["resource"].clone(), n[0]["deficit"].clone()),
            (json!("steel"), json!(30.0))
        );
        // without a lines read the idle counts are unknown, never zero
        let r = economy_row(h, &economy, None, None, None);
        assert!(r["idle"]["military"].is_null());
    }

    #[test]
    fn one_row_a_month() {
        let mut lane = EconomyLane::default();
        let mem: BTreeMap<String, Value> = BTreeMap::new();
        let start = crate::plan_predicate::date_hour("1936.1.1").unwrap();
        let econ = json!({"factory_trigger_count": {"civilian": 35, "military": 28, "naval": 10}});
        let mut rows = 0;
        for day in 0..62 {
            let pic = crate::owners::picture_with(
                start + day * 24,
                &[((ECONOMY, json!({})), econ.clone())],
            );
            rows += lane.decide(&pic, &mem, &json!({}), &[], &[]).records.len();
        }
        assert_eq!(rows, 3, "January, February, March");
    }
}
