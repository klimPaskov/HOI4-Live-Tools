//! Slot and pool owners (ARCHITECTURE-PLAN-1213 §3.6, draft 0): one interface for every slot
//! and pool (focus, each research slot, factories, dockyards, political power, experience,
//! advisers, decisions, operatives, wings, fleets, armies without a task, trade, occupation).
//! It enumerates what the game offers now, values each option, takes the best. A plan row is a
//! prior that raises a value, never a precondition; a refused option is removed by its cause,
//! never the slot. An idle slot with an untaken option is the idle watchdog's fault.
//!
//! Dual utility (X2-ARCHITECTURES A1): each option has a RANK (3 a plan row, 2 a class rule,
//! 1 computed value only) and a value inside its rank; the best rank present wins, the value
//! orders inside it. Only options the game offers now are considered.

use crate::exec_core::{Order, Picture};
use serde_json::Value;
use std::collections::BTreeSet;

/// One thing the game offers for a slot now.
#[derive(Clone, Debug)]
pub struct Choice {
    /// the game's own id (a focus, a technology, an idea, a design ...)
    pub id: String,
    /// the facts the choice was enumerated from (its order's cause)
    pub cause: String,
    pub data: Value,
}

pub trait Pool {
    fn name(&self) -> &'static str;
    /// idle units of the pool now (free research slots, unassigned factories, PP above reserve)
    fn free(&self, pic: &Picture) -> u32;
    /// what the game offers now, enumerated from the picture (mod-dynamic: never a fixed list)
    fn options(&self, pic: &Picture) -> Vec<Choice>;
    /// (rank, value) of a choice: rank 3 a plan row names it, 2 a class rule wants it, 1 its
    /// computed value alone; a non-finite value drops it
    fn value(&self, c: &Choice, pic: &Picture, plan: &Value) -> (u8, f64);
    fn order(&self, c: &Choice, pic: &Picture) -> Order;
}

/// The best `free` choices not refused (by id), highest value first, as orders carrying their
/// value and cause.
pub fn take_best(
    pool: &dyn Pool,
    pic: &Picture,
    plan: &Value,
    refused: &BTreeSet<String>,
) -> Vec<Order> {
    let free = pool.free(pic) as usize;
    if free == 0 {
        return Vec::new();
    }
    let mut scored: Vec<((u8, f64), Choice)> = pool
        .options(pic)
        .into_iter()
        .filter(|c| !refused.contains(&c.id))
        .map(|c| (pool.value(&c, pic, plan), c))
        .filter(|((_, v), _)| v.is_finite())
        .collect();
    scored.sort_by(|a, b| {
        b.0 .0
            .cmp(&a.0 .0)
            .then(b.0 .1.total_cmp(&a.0 .1))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    scored
        .into_iter()
        .take(free)
        .map(|((rank, v), c)| {
            let mut o = pool.order(&c, pic);
            o.value = rank as f64 * 1e6 + v;
            if o.cause.is_empty() {
                o.cause = c.cause.clone();
            }
            o
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Slots;
    impl Pool for Slots {
        fn name(&self) -> &'static str {
            "research_slot"
        }
        fn free(&self, _: &Picture) -> u32 {
            2
        }
        fn options(&self, _: &Picture) -> Vec<Choice> {
            ["a", "b", "c"]
                .iter()
                .map(|id| Choice {
                    id: id.to_string(),
                    cause: format!("offered:{id}"),
                    data: json!({}),
                })
                .collect()
        }
        fn value(&self, c: &Choice, _: &Picture, plan: &Value) -> (u8, f64) {
            let prior = plan["prefer"]
                .as_array()
                .is_some_and(|p| p.iter().any(|x| x == &json!(c.id)));
            (if prior { 3 } else { 1 }, c.id.as_bytes()[0] as f64)
        }
        fn order(&self, c: &Choice, _: &Picture) -> Order {
            Order::new(
                "research",
                c.id.clone(),
                "hoi4_research_start",
                json!({"technology": c.id}),
            )
        }
    }

    #[test]
    fn with_no_plan_the_best_valued_options_fill_every_free_slot() {
        let o = take_best(&Slots, &Picture::default(), &json!({}), &BTreeSet::new());
        assert_eq!(
            o.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["c", "b"]
        );
        assert_eq!(o[0].cause, "offered:c");
    }

    #[test]
    fn a_plan_row_raises_a_value_and_a_refused_option_leaves_only_itself() {
        let refused: BTreeSet<String> = ["c".to_string()].into();
        let o = take_best(
            &Slots,
            &Picture::default(),
            &json!({"prefer": ["a"]}),
            &refused,
        );
        assert_eq!(
            o.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }
}
