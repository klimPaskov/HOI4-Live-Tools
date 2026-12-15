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
    l["factory_counters"]["requested_factories_raw_signed"].as_i64().unwrap_or(0)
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
    let civ = c["civilian"].as_i64();
    let mil = c["military"].as_i64();
    let dock = c["naval"].as_i64();
    let lines: Vec<Value> = production.and_then(|p| p["lines"].as_array().cloned()).unwrap_or_default();
    let on = |kind: &str| lines.iter().filter(|l| l["line_kind"] == json!(kind)).map(requested).sum::<i64>();
    let idle_of = |total: Option<i64>, kind: &str| match (total, production) {
        (Some(t), Some(_)) => json!((t - on(kind)).max(0)),
        _ => Value::Null,
    };
    let mut queue: BTreeMap<String, i64> = BTreeMap::new();
    let qlines: Vec<Value> = construction.and_then(|q| q["lines"].as_array().cloned()).unwrap_or_default();
    for l in &qlines {
        let b = l["building"]["key"].as_str().or(l["line_kind"].as_str()).unwrap_or("?");
        *queue.entry(b.to_string()).or_insert(0) += l["amount_raw_signed"].as_i64().unwrap_or(1).max(1);
    }
    let mut deficits = Map::new();
    let mut stock_total = 0.0;
    for r in stockpile.and_then(|s| s["equipment"].as_array().cloned()).unwrap_or_default() {
        let Some(a) = r["archetype"].as_str() else { continue };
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
            vec![(ECONOMY.to_string(), json!({}))]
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
            d.records.push(economy_row(pic.hour, e, pic.get("production"), pic.get("stockpile"), pic.get("construction")));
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
        assert_eq!(year_month(crate::plan_predicate::date_hour("1939.12.31").unwrap() + 23), (1939, 12));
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
            let pic = crate::owners::picture_with(start + day * 24, &[((ECONOMY, json!({})), econ.clone())]);
            rows += lane.decide(&pic, &mem, &json!({}), &[], &[]).records.len();
        }
        assert_eq!(rows, 3, "January, February, March");
    }
}
