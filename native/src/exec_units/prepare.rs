//! PREPARE, THEN DECLARE, THEN EXECUTE (for any country and any war or operation).
//!
//! Planning is a large lever on an attack's outcome (the odds model's planning term, odds.rs),
//! and moved divisions lose it. Three rules follow:
//!
//! 1. An army whose own plan is drawn (a front) or executing is not
//!    reshaped: no merge, detach or group change names it, because moved divisions lose
//!    their planning. The one exception is a computed emergency: an army standing on a war
//!    segment whose defence odds are below `units.prepare.emergency_defend` (holding a breaking
//!    line is worth more than the planning the move costs).
//! 2. An operation leaves Prepare by its attack odds, not by a planning threshold (ops.rs,
//!    `prepare_decision`): at once when the odds at the current planning clear the attack line,
//!    waiting while the odds projected at the latest date would clear it, released as not viable
//!    when they would not.
//! 3. A dated war is prepared from `units.prepare.horizon_days` before its date (default three
//!    planning leads: composing the armies, drawing their lines and building the planning each
//!    took about a lead in a live bed), so the planning builds before hour zero.

use serde_json::Value;
use std::collections::BTreeSet;

use super::core_draft::GameHour;
use super::front::{FrontModel, Relation};
use super::world::World;

/// A war segment whose defence odds fall below this is an emergency for the armies on it.
pub const EMERGENCY_DEFEND: f64 = 0.35;
/// The preparation horizon of a dated war, in planning leads.
pub const HORIZON_LEADS: f64 = 3.0;

/// The plan's preparation keys (`units.prepare`), each optional.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepare {
    pub emergency_defend: f64,
    /// game days before a dated declaration its war is prepared; None: HORIZON_LEADS leads
    pub horizon_days: Option<f64>,
    /// the planning cap and its gain a game day in use (the game's defines or the plan's cap)
    pub cap: f64,
    pub gain: f64,
}

impl Default for Prepare {
    fn default() -> Self {
        let fig = super::ops::planning_figure(None);
        Prepare {
            emergency_defend: EMERGENCY_DEFEND,
            horizon_days: None,
            cap: fig.max,
            gain: fig.gain,
        }
    }
}

impl Prepare {
    /// From the plan's keys and the planning figure in use (`units.planning_cap` over its cap).
    pub fn from_plan(plan: &Value, fig: &super::ops::PlanningFigure) -> Prepare {
        let k = &plan["units"]["prepare"];
        let num = |n: &str| k[n].as_f64().filter(|x| x.is_finite() && *x >= 0.0);
        let d = Prepare::default();
        Prepare {
            emergency_defend: num("emergency_defend").unwrap_or(d.emergency_defend),
            horizon_days: num("horizon_days"),
            cap: plan["units"]["planning_cap"].as_f64().filter(|c| *c > 0.0).unwrap_or(fig.max),
            gain: fig.gain,
        }
    }

    /// The preparation lead of a dated war in game hours, from its planning lead.
    pub fn horizon(&self, lead: GameHour) -> GameHour {
        match self.horizon_days {
            Some(d) => ((d * 24.0).round() as GameHour).max(lead),
            None => (lead as f64 * HORIZON_LEADS).round() as GameHour,
        }
    }
}

/// The armies whose own plan stands: executing, or a front in the read (planning builds on a
/// front line from the hour it is drawn, offensive or not).
pub fn army_plans(w: &World) -> BTreeSet<String> {
    w.armies
        .iter()
        .filter(|a| a.executing || a.orders.iter().any(|o| o.kind == "front"))
        .map(|a| a.name.clone())
        .collect()
}

/// The armies in a computed emergency: standing on a war segment whose defence odds are below
/// the plan's bound.
pub fn emergencies(w: &World, m: &FrontModel, p: &Prepare) -> BTreeSet<String> {
    m.segments
        .iter()
        .filter(|s| s.relation == Relation::War && !s.own.is_empty() && s.defend.p < p.emergency_defend)
        .flat_map(|s| s.own.iter().filter_map(|i| w.divs.get(*i).and_then(|d| d.army.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dated_war_is_prepared_three_leads_ahead_unless_the_plan_names_its_horizon() {
        let p = Prepare::default();
        assert_eq!(p.horizon(15 * 24), 45 * 24);
        let q = Prepare::from_plan(&serde_json::json!({"units": {"prepare": {"horizon_days": 30}}}), &Default::default());
        assert_eq!(q.horizon(15 * 24), 30 * 24);
        // never shorter than the planning lead itself
        let r = Prepare::from_plan(&serde_json::json!({"units": {"prepare": {"horizon_days": 5}}}), &Default::default());
        assert_eq!(r.horizon(15 * 24), 15 * 24);
    }
}
