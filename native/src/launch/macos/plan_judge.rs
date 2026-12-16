//! Battle-plan orders (army_offensive, army_front, army_plan, army_fallback / area defence) judged by a later look
//! from their noted expectation: what the tool saw before the post is kept in the `Posted` receipt, and the look
//! reads the plan fresh without entering the tool, so it never waits for the input controller and never takes its
//! baseline from the state after the order.

use super::journal::Outcome;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const KIND: &str = "plan_order";

/// Note the expectation for the receipt, only when the post's verdict is deferred (the journal takes it right after
/// that one read; a windowed settlement drops it).
pub(super) fn note(expect: Value) {
    if crate::image::verdict_mode() == crate::image::VerdictMode::Defer {
        crate::image::note_expect(expect);
    }
}

/// A look on an image of the same game hour as the post settles only a reached target.
pub(super) fn in_mode(out: Outcome, early: bool) -> Outcome {
    match out {
        Outcome::Reached(_) => out,
        _ if early => Outcome::Unknown,
        o => o,
    }
}

/// An area order (`fallback` false) is proven by its states standing in the army's area order; a fallback line or a
/// new area order by the army's plan orders growing from the count before the post.
pub(super) fn area_or_fallback(e: &Value, now: usize, area_states: Option<&[i32]>) -> Outcome {
    let army = &e["army"];
    if e["fallback"] != Value::Bool(true) {
        let asked: Vec<i64> = ints(&e["states"]);
        if let Some(held) = area_states {
            if asked
                .iter()
                .all(|s| held.iter().any(|h| i64::from(*h) == *s))
            {
                return Outcome::Reached(serde_json::json!({"army": army, "area_states": held}));
            }
        }
    }
    let before = count(&e["before"]);
    super::settle::order_growth(before, now)
        .outcome(serde_json::json!({"army": army, "plan_orders": now}))
}

/// A deleted order is gone from the army's orders.
pub(super) fn deleted(e: &Value, ids: &[i32]) -> Outcome {
    let order = e["order"].as_i64().unwrap_or(-1);
    let detail = serde_json::json!({"army": e["army"], "order": order, "orders_left": ids.len()});
    if ids.iter().any(|i| i64::from(*i) == order) {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Reached(detail)
    }
}

/// A cleared plan has no order left.
pub(super) fn cleared(e: &Value, left: usize, kinds: Value) -> Outcome {
    let detail = serde_json::json!({"army": e["army"], "orders_left": left, "left": kinds});
    if left == 0 {
        Outcome::Reached(detail)
    } else {
        Outcome::Unchanged(detail)
    }
}

/// Divisions wanted per order, as noted (order id -> division pointers).
pub(super) fn sets_value(m: &BTreeMap<i32, BTreeSet<u64>>) -> Value {
    Value::Object(
        m.iter()
            .map(|(o, s)| (o.to_string(), serde_json::json!(s)))
            .collect(),
    )
}

pub(super) fn sets_of(v: &Value) -> BTreeMap<i32, BTreeSet<u64>> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(o, s)| {
            let set = s.as_array()?.iter().filter_map(Value::as_u64).collect();
            Some((o.parse().ok()?, set))
        })
        .collect()
}

pub(super) fn ints(v: &Value) -> Vec<i64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

pub(super) fn count(v: &Value) -> usize {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_look_on_the_post_hour_settles_only_a_reached_target() {
        assert!(matches!(
            in_mode(Outcome::Unchanged(json!(0)), true),
            Outcome::Unknown
        ));
        assert!(matches!(
            in_mode(Outcome::Diverged(json!(0)), true),
            Outcome::Unknown
        ));
        assert!(matches!(
            in_mode(Outcome::Reached(json!(0)), true),
            Outcome::Reached(_)
        ));
        assert!(matches!(
            in_mode(Outcome::Unchanged(json!(0)), false),
            Outcome::Unchanged(_)
        ));
    }

    #[test]
    fn an_area_order_is_its_states_and_a_fallback_its_orders_growing_from_the_noted_count() {
        let area = json!({"kind": KIND, "tool": "army_area_defense", "army": "A", "states": [5, 6], "before": 2});
        assert!(matches!(
            area_or_fallback(&area, 2, Some(&[5, 6, 7])),
            Outcome::Reached(_)
        ));
        assert!(matches!(
            area_or_fallback(&area, 2, Some(&[5])),
            Outcome::Unchanged(_)
        ));
        let fb = json!({"kind": KIND, "tool": "army_fallback", "army": "A", "fallback": true, "states": [5], "before": 2});
        assert!(matches!(
            area_or_fallback(&fb, 3, None),
            Outcome::Reached(_)
        ));
        assert!(matches!(
            area_or_fallback(&fb, 2, None),
            Outcome::Unchanged(_)
        ));
    }

    #[test]
    fn the_wanted_divisions_per_order_survive_the_receipt() {
        let m: BTreeMap<i32, BTreeSet<u64>> = [(4, [7u64, 9].into()), (12, BTreeSet::new())].into();
        assert_eq!(sets_of(&sets_value(&m)), m);
    }

    #[test]
    fn a_delete_and_a_clear_are_read_from_the_orders_left() {
        let e = json!({"army": "A", "order": 9});
        assert!(matches!(deleted(&e, &[3, 4]), Outcome::Reached(_)));
        assert!(matches!(deleted(&e, &[3, 9]), Outcome::Unchanged(_)));
        assert!(matches!(cleared(&e, 0, json!([])), Outcome::Reached(_)));
        assert!(matches!(cleared(&e, 1, json!([])), Outcome::Unchanged(_)));
    }
}
