//! ONE VALUE FUNCTION: V(picture) in factory-years, the unit the owner lanes already count in.
//!
//! V is a sum of terms that already exist, each read from the picture:
//! - factories: the own civilian, military and naval factories (hoi4_economy
//!   `factory_trigger_count`), one factory-year each;
//! - victory points: the victory points of the states the country controls (an own state the
//!   enemy controls is not counted, an enemy state taken is);
//! - war: the war value of the wars (exec_units::assess::war_value, -1 lost .. 1 won), read only;
//! - manpower: the country's manpower;
//! - equipment: the stock of every equipment row.
//!
//! The weights turn each term into factory-years. They are computed from the run's first reads
//! (the baseline): what the country holds at the start is worth its economy, so a victory point
//! is worth `factories / victory points`, a soldier `factories / manpower`, an equipment piece
//! `factories / stock`, and a war's swing from lost to won the economy (`factories`). The plan's
//! `value.weights` (factories, vp, war, manpower, equipment) multiply them: a prior, never a
//! precondition. The weights are kept once computed, so V moves with what changes after.
//!
//! An order's value is its estimated change of V ([`dv`]); a pool compares orders by the change
//! of V per unit of the pool spent ([`per_spend`]).

use crate::exec_units::assess::{enemy_reads, war_value};
use crate::exec_units::core_draft::Picture as DraftPicture;
use crate::exec_units::world::{TemplateBook, World};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The memory key of the weights (the baseline, kept for the run).
pub const WEIGHTS_KEY: &str = "value:weights";
/// The memory key of the last V and its terms.
pub const V_KEY: &str = "value:V";
/// The term names, in the order V sums them.
pub const TERMS: [&str; 5] = ["factories", "vp", "war", "manpower", "equipment"];

/// The raw reads of the terms (None: not read in this picture).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reads {
    pub factories: Option<f64>,
    pub vp: Option<f64>,
    pub war: Option<f64>,
    pub manpower: Option<f64>,
    pub equipment: Option<f64>,
}

impl Reads {
    pub fn get(&self, term: &str) -> Option<f64> {
        match term {
            "factories" => self.factories,
            "vp" => self.vp,
            "war" => self.war,
            "manpower" => self.manpower,
            "equipment" => self.equipment,
            _ => None,
        }
    }
}

/// The own factories of an hoi4_economy body.
pub fn factories_of(economy: &Value) -> Option<f64> {
    let c = &economy["factory_trigger_count"];
    let n: Vec<f64> = ["civilian", "military", "naval"]
        .iter()
        .filter_map(|k| c[*k].as_f64())
        .collect();
    (!n.is_empty()).then(|| n.iter().sum())
}

/// The equipment stock of a stockpile section body (every row's stock).
pub fn equipment_of(stockpile: &Value) -> Option<f64> {
    let rows = stockpile["equipment"].as_array()?;
    Some(rows.iter().filter_map(|r| r["stockpile"].as_f64()).sum())
}

/// The victory points of the states `w`'s player controls.
pub fn vp_held(w: &World) -> Option<f64> {
    let me = w.player.as_deref()?;
    if w.states.is_empty() {
        return None;
    }
    Some(
        w.states
            .values()
            .filter(|s| s.controller.as_deref() == Some(me))
            .map(|s| s.vp)
            .sum(),
    )
}

/// The mean war value over the wars the player fights (None: at peace or unread).
pub fn war_of(w: &World, wars: Option<&Value>, stats: Option<&Value>) -> Option<f64> {
    let me = w.player.clone()?;
    let tags: Vec<String> = w.enemies.iter().cloned().collect();
    if tags.is_empty() {
        return None;
    }
    let reads = enemy_reads(wars, stats, &me, &tags);
    war_value(w, &reads, &BTreeMap::new()).0
}

/// The reads of one core picture (the units layer's world for states and wars).
pub fn reads(pic: &crate::exec_core::Picture, plan: &Value) -> Reads {
    let draft: DraftPicture = crate::exec_units::core_lane::picture(pic);
    let w = World::from_picture(&draft, &TemplateBook::default(), plan);
    let economy = pic
        .extra
        .iter()
        .find(|(k, _)| k.starts_with("hoi4_economy"))
        .map(|(_, v)| v.as_ref());
    let war = war_of(
        &w,
        draft.body("wars"),
        draft.extra_of("hoi4_war_stats").next(),
    );
    Reads {
        factories: economy.and_then(factories_of),
        vp: vp_held(&w),
        war,
        manpower: pic
            .get("country")
            .and_then(|c| c["fields"]["manpower"]["value"].as_f64()),
        equipment: pic.get("stockpile").and_then(equipment_of),
    }
}

/// The weights from the baseline reads, in factory-years per unit of each term, times the plan's
/// `value.weights` prior. `kept`: the weights already computed (kept terms are not recomputed).
/// A term whose baseline is unread or zero has no weight yet (left out of V until it has one).
pub fn weights(base: &Reads, plan: &Value, kept: Option<&Value>) -> BTreeMap<String, f64> {
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    if let Some(k) = kept.and_then(Value::as_object) {
        for (t, v) in k {
            if let Some(x) = v.as_f64() {
                out.insert(t.clone(), x);
            }
        }
    }
    let Some(f) = base.factories.filter(|f| *f > 0.0) else {
        return out;
    };
    let prior = |t: &str| {
        plan["value"]["weights"][t]
            .as_f64()
            .filter(|x| x.is_finite())
            .unwrap_or(1.0)
    };
    for t in TERMS {
        if out.contains_key(t) {
            continue;
        }
        let w = match t {
            "factories" => Some(1.0),
            "war" => Some(f),
            other => base.get(other).filter(|x| *x > 0.0).map(|x| f / x),
        };
        if let Some(w) = w {
            out.insert(t.to_string(), w * prior(t));
        }
    }
    out
}

/// V and its terms in factory-years (terms unread or without a weight are left out and named).
pub fn value(r: &Reads, w: &BTreeMap<String, f64>) -> (f64, Value) {
    let mut terms = serde_json::Map::new();
    let mut missing = Vec::new();
    let mut v = 0.0;
    for t in TERMS {
        // at peace the war term is zero, not missing
        let x = if t == "war" {
            Some(r.war.unwrap_or(0.0))
        } else {
            r.get(t)
        };
        match (x, w.get(t)) {
            (Some(x), Some(k)) => {
                v += x * k;
                terms.insert(t.to_string(), json!(x * k));
            }
            _ => missing.push(t),
        }
    }
    (v, json!({"terms": terms, "missing": missing}))
}

/// An order's estimated change of V: its effect on each term (in the term's own unit) times the
/// term's weight.
pub fn dv(effect: &BTreeMap<String, f64>, w: &BTreeMap<String, f64>) -> f64 {
    effect
        .iter()
        .filter_map(|(t, x)| w.get(t).map(|k| x * k))
        .sum()
}

/// The change of V per unit of the pool spent (a free order: its change of V).
pub fn per_spend(dv: f64, spent: f64) -> f64 {
    if spent > 0.0 {
        dv / spent
    } else {
        dv
    }
}

/// The core's daily value record (kind "value", by "core:value") and the memory value of V.
pub fn record(hour: i64, v: f64, detail: &Value, w: &BTreeMap<String, f64>) -> (Value, Value) {
    let row = json!({"v": 1, "hour": hour, "by": "core:value", "kind": "value", "value": v,
        "unit": "factory-years", "terms": detail["terms"], "missing": detail["missing"], "weights": w});
    (row, json!({"V": v, "hour": hour, "terms": detail["terms"]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(f: f64, vp: f64, war: Option<f64>, mp: f64, eq: f64) -> Reads {
        Reads {
            factories: Some(f),
            vp: Some(vp),
            war,
            manpower: Some(mp),
            equipment: Some(eq),
        }
    }

    /// At the baseline every held term is worth the economy; ground and men lost lower V.
    #[test]
    fn v_counts_in_factory_years_from_the_baseline() {
        let base = r(100.0, 50.0, None, 1e6, 2e5);
        let w = weights(&base, &json!({}), None);
        assert_eq!(w["vp"], 2.0);
        assert_eq!(w["war"], 100.0);
        let (v0, _) = value(&base, &w);
        assert!((v0 - 400.0).abs() < 1e-9, "{v0}");
        let held = r(100.0, 50.0, Some(0.2), 0.95e6, 2e5);
        let lost = r(100.0, 35.0, Some(-0.4), 0.9e6, 1.8e5);
        assert!(value(&lost, &w).0 < value(&held, &w).0);
        assert!(value(&lost, &w).0 < v0);
    }

    /// The plan's weights are a prior that multiplies the computed ones; kept weights stay.
    #[test]
    fn the_plan_weights_are_a_prior_and_the_weights_are_kept() {
        let base = r(100.0, 50.0, None, 1e6, 2e5);
        let w = weights(&base, &json!({"value": {"weights": {"vp": 3.0}}}), None);
        assert_eq!(w["vp"], 6.0);
        let kept = json!(w);
        let later = weights(&r(10.0, 5.0, None, 1.0, 1.0), &json!({}), Some(&kept));
        assert_eq!(later, w);
        assert!(
            weights(&Reads::default(), &json!({}), None).is_empty(),
            "no economy read: no weight"
        );
    }

    /// An order's change of V, and per unit of the pool spent.
    #[test]
    fn an_order_value_is_its_change_of_v_per_unit_spent() {
        let w = weights(&r(100.0, 50.0, None, 1e6, 2e5), &json!({}), None);
        let take = BTreeMap::from([("vp".to_string(), 5.0)]);
        let build = BTreeMap::from([("factories".to_string(), 3.0)]);
        assert_eq!(dv(&take, &w), 10.0);
        assert_eq!(dv(&build, &w), 3.0);
        // the larger change of V loses when it costs more of the pool per unit
        assert!(dv(&take, &w) > dv(&build, &w));
        assert!(per_spend(dv(&take, &w), 4.0) < per_spend(dv(&build, &w), 1.0));
        assert_eq!(per_spend(3.0, 0.0), 3.0);
        let (v, d) = value(
            &Reads {
                factories: Some(100.0),
                ..Default::default()
            },
            &w,
        );
        assert_eq!(v, 100.0);
        assert_eq!(d["missing"], json!(["vp", "manpower", "equipment"]));
    }
}
