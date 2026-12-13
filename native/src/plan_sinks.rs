//! Idle sinks (owner, 29 Nov 2026): when the plan has no row due for a resource that piles up,
//! the lane that spends it falls back to the evaluators' ranking of what the resource can buy
//! now, unless the plan names what it is saving for with a date; every such spend is logged
//! with its reason and value, and a sink no evaluator ranks is held with that reason (nothing
//! here invents a ranking).
//!
//! Plan key `idle_sinks` (written by `scripts/hoi4facts/evaluate.py sinks` from the evaluators,
//! the saving by the plan engineer):
//! ```json
//! "idle_sinks": {
//!   "army_experience": {
//!     "evaluator": "force.subdoctrines",
//!     "rank": {"land": [{"id": "mobile_infantry", "track": "infantry", "value": 0.041,
//!                        "why": "R +4.1% over line, attacker and armour"}]},
//!     "saving_for": {"what": "grand_battleplan swap", "until": "1938.06.01"}},
//!   "navy_experience": {"held": "no evaluator ranks the naval doctrines yet"}
//! }
//! ```
//! Pools: political_power, army_experience, navy_experience, air_experience, command_power,
//! mio_points, operatives, scientists, breakthrough_points, civilian_factories,
//! military_factories. Political power is valued at run time from the seats' own options
//! (crate::pick_value, the value model of evaluators/value.py), so its entry carries only a
//! `saving_for` when the plan saves.
use super::{list, text, GameHour};
use serde_json::Value;

/// One ranked buy of a pool, best value first.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Ranked {
    pub id: String,
    /// the doctrine track it sits on (subdoctrines), when the ranking names one
    pub track: Option<String>,
    pub value: f64,
    pub why: String,
}

/// The plan's dated saving for `pool` (`idle_sinks.<pool>.saving_for` {what, until}): the
/// reason while the game date is before `until`. A saving without a readable date is no saving
/// (the owner's rule: a saving names its date), and is said so.
pub(super) fn saving(plan: &Value, pool: &str, now: GameHour) -> Option<String> {
    let s = &plan["idle_sinks"][pool]["saving_for"];
    if s.is_null() {
        return None;
    }
    let what = match text(&s["what"]) {
        "" => "an unnamed buy",
        w => w,
    };
    let until = text(&s["until"]);
    let hour = crate::plan_predicate::date_hour(until)?;
    (now < hour).then(|| format!("saved for {what} until {until} (the plan's dated saving)"))
}

/// The evaluators' ranking of `pool` for `folder` (`idle_sinks.<pool>.rank.<folder>`), best
/// value first; entries without an id are dropped.
pub(super) fn rank(plan: &Value, pool: &str, folder: &str) -> Vec<Ranked> {
    let mut out: Vec<Ranked> = list(&plan["idle_sinks"][pool]["rank"], folder)
        .iter()
        .filter_map(|r| {
            let id = text(&r["id"]);
            (!id.is_empty()).then(|| Ranked {
                id: id.to_string(),
                track: r["track"].as_str().map(String::from),
                value: r["value"].as_f64().unwrap_or(0.0),
                why: text(&r["why"]).to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.value.total_cmp(&a.value));
    out
}

/// Why `pool` has no ranking (`idle_sinks.<pool>.held`), else the default reason.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn held_reason(plan: &Value, pool: &str) -> String {
    match text(&plan["idle_sinks"][pool]["held"]) {
        "" => format!(
            "no evaluator ranks what {} buys and the plan names nothing (idle_sinks.{pool})",
            pool.replace('_', " ")
        ),
        why => why.to_string(),
    }
}

/// The experience pool of a doctrine folder kind (army, air, navy).
pub(super) fn xp_pool(kind: &str) -> &'static str {
    match kind {
        "air" => "air_experience",
        "navy" => "navy_experience",
        _ => "army_experience",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hour(d: &str) -> GameHour {
        crate::plan_predicate::date_hour(d).unwrap()
    }

    #[test]
    fn a_saving_holds_until_its_date_and_needs_one() {
        let plan = json!({"idle_sinks": {"army_experience": {"saving_for":
            {"what": "the grand doctrine swap", "until": "1938.6.1"}}}});
        let why = saving(&plan, "army_experience", hour("1938.1.1")).unwrap();
        assert!(
            why.contains("the grand doctrine swap") && why.contains("1938.6.1"),
            "{why}"
        );
        assert!(saving(&plan, "army_experience", hour("1938.6.2")).is_none());
        assert!(saving(&plan, "navy_experience", hour("1938.1.1")).is_none());
        // no date: no saving
        let undated = json!({"idle_sinks": {"political_power": {"saving_for": {"what": "x"}}}});
        assert!(saving(&undated, "political_power", hour("1938.1.1")).is_none());
    }

    #[test]
    fn the_ranking_is_best_value_first_and_a_pool_without_one_says_why() {
        let plan = json!({"idle_sinks": {
            "army_experience": {"rank": {"land": [
                {"id": "a", "track": "infantry", "value": 0.01},
                {"id": "b", "track": "armor", "value": 0.05, "why": "armour R"},
                {"value": 0.9}]}},
            "navy_experience": {"held": "no evaluator ranks the naval doctrines yet"}}});
        let r = rank(&plan, "army_experience", "land");
        assert_eq!(
            r.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a"]
        );
        assert_eq!(r[0].track.as_deref(), Some("armor"));
        assert!(rank(&plan, "army_experience", "naval").is_empty());
        assert_eq!(
            held_reason(&plan, "navy_experience"),
            "no evaluator ranks the naval doctrines yet"
        );
        assert!(held_reason(&plan, "air_experience").contains("idle_sinks.air_experience"));
        assert_eq!(xp_pool("navy"), "navy_experience");
        assert_eq!(xp_pool("army"), "army_experience");
    }
}
