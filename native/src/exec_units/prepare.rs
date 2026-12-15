//! PREPARE, THEN DECLARE, THEN EXECUTE (for any country and any war or operation).
//!
//! Planning is the largest lever on an attack's outcome the lane holds: a model fitted on 1,078
//! recorded battles values a unit of planning bonus at about +8 logit, and the winning runs
//! executed at 0.32-0.56 where a losing bed executed at 0.08-0.26. Three rules follow:
//!
//! 1. An army whose own plan is drawn (a front) or executing is not
//!    reshaped: no merge, detach or group change names it, because moved divisions lose
//!    their planning. The one exception is a computed emergency: an army standing on a war
//!    segment whose defence odds are below `units.prepare.emergency_defend` (holding a breaking
//!    line is worth more than the planning the move costs).
//! 2. A drawn plan executes when the planning read of its armies reaches the bound
//!    (`units.prepare.execute_planning`, default one game day of gain short of the cap: the read
//!    lags a day), or when waiting costs more than it gains: a day of waiting gains
//!    `planning_logit` x the daily planning gain, and costs the log-odds the enemy's growth on the
//!    same segments takes away (the odds model's sharpness x the daily log growth of the enemy
//!    seen there).
//! 3. A dated war is prepared from `units.prepare.horizon_days` before its date (default three
//!    planning leads: composing the armies, drawing their lines and building the planning each
//!    took about a lead in a live bed), so the planning builds before hour zero.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use super::core_draft::GameHour;
use super::front::{FrontModel, Relation};
use super::world::World;

/// The fitted value of a unit of planning bonus, in logit of the battle's outcome.
pub const PLANNING_LOGIT: f64 = 8.0;
/// A war segment whose defence odds fall below this is an emergency for the armies on it.
pub const EMERGENCY_DEFEND: f64 = 0.35;
/// The declaration rule's own default wait for an unprepared operation (game days), when no
/// operation of the plan names `planning_gate.max_wait_days` or `max_wait_days`.
pub const DECLARE_WAIT_DAYS: i64 = 10;
/// The preparation horizon of a dated war, in planning leads.
pub const HORIZON_LEADS: f64 = 3.0;

/// The plan's preparation keys (`units.prepare`), each optional.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepare {
    /// the planning bonus at which a drawn plan executes; None: the cap less one day of gain
    pub execute_planning: Option<f64>,
    pub planning_logit: f64,
    pub emergency_defend: f64,
    /// game days before a dated declaration its war is prepared; None: HORIZON_LEADS leads
    pub horizon_days: Option<f64>,
    /// the odds model's sharpness (log-odds per unit of log force ratio)
    pub sharpness: f64,
    /// the planning cap and its gain a game day in use (the game's defines or the plan's cap)
    pub cap: f64,
    pub gain: f64,
}

impl Default for Prepare {
    fn default() -> Self {
        let fig = super::ops::planning_figure(None);
        Prepare {
            execute_planning: None,
            planning_logit: PLANNING_LOGIT,
            emergency_defend: EMERGENCY_DEFEND,
            horizon_days: None,
            sharpness: super::odds::GroundRules::vanilla().sharpness,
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
            execute_planning: num("execute_planning"),
            planning_logit: num("planning_logit").unwrap_or(d.planning_logit),
            emergency_defend: num("emergency_defend").unwrap_or(d.emergency_defend),
            horizon_days: num("horizon_days"),
            sharpness: d.sharpness,
            cap: plan["units"]["planning_cap"].as_f64().filter(|c| *c > 0.0).unwrap_or(fig.max),
            gain: fig.gain,
        }
    }

    /// The planning bonus a plan waits for under the cap and daily gain in use.
    pub fn bound(&self) -> f64 {
        self.execute_planning.unwrap_or((self.cap - self.gain).max(0.0)).min(self.cap)
    }

    /// The preparation lead of a dated war in game hours, from its planning lead.
    pub fn horizon(&self, lead: GameHour) -> GameHour {
        match self.horizon_days {
            Some(d) => ((d * 24.0).round() as GameHour).max(lead),
            None => (lead as f64 * HORIZON_LEADS).round() as GameHour,
        }
    }
}

/// The game hours a declaration on any of `enemies` waits for its unprepared operation: the
/// shortest `planning_gate.max_wait_days` (or `max_wait_days`) of the plan's operations against
/// them, else DECLARE_WAIT_DAYS.
pub fn declare_wait(plan: &Value, enemies: &[String]) -> GameHour {
    plan["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|op| op["enemies"].as_array().into_iter().flatten().any(|e| e.as_str().is_some_and(|e| enemies.iter().any(|x| x == e))))
        .filter_map(|op| op["planning_gate"]["max_wait_days"].as_i64().or_else(|| op["max_wait_days"].as_i64()))
        .min()
        .unwrap_or(DECLARE_WAIT_DAYS)
        .max(0)
        * 24
}

/// The enemy seen across a plan's segments when its line was drawn, and now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnemyWatch {
    pub first: f64,
    pub now: f64,
    pub days: f64,
}

/// Execute now (and why) or wait (and why).
#[derive(Clone, Debug, PartialEq)]
pub enum Go {
    Execute(String),
    Wait(String),
}

/// Whether a drawn plan executes now: rule 2 of the module.
/// `waited_days`: game days since its line was drawn (a read that never shows the planning
/// rise does not hold it past the whole lead and a day).
pub fn execute_or_wait(p: &Prepare, planning: Option<f64>, enemy: Option<EnemyWatch>, waited_days: f64) -> Go {
    let (cap, gain) = (p.cap, p.gain);
    let bound = p.bound();
    if gain > 0.0 && waited_days >= bound / gain + 1.0 {
        return Go::Execute(format!("it waited {waited_days:.1} game days, the whole lead to the bound {bound:.3} and a day: the planning read is not rising as the defines say"));
    }
    let Some(x) = planning else {
        return Go::Execute("no planning read answers for its armies: it executes as the plan dates it".into());
    };
    if x >= bound {
        return Go::Execute(format!("its planning {x:.3} reached the bound {bound:.3} (cap {cap} less a day of gain)"));
    }
    if gain <= 0.0 {
        return Go::Execute(format!("its planning {x:.3} gains nothing a day: waiting buys nothing"));
    }
    let gain_a_day = p.planning_logit * gain;
    if let Some(e) = enemy.filter(|e| e.days >= 1.0 && e.first > 0.0 && e.now > e.first) {
        let cost_a_day = p.sharpness * (e.now / e.first).ln() / e.days;
        if cost_a_day >= gain_a_day {
            return Go::Execute(format!(
                "the enemy facing it grew {:.1} -> {:.1} in {:.1} days: waiting costs {cost_a_day:.2} logit a day against {gain_a_day:.2} gained by planning",
                e.first, e.now, e.days
            ));
        }
    }
    Go::Wait(format!("its planning {x:.3} is {:.1} game days short of the bound {bound:.3}; a day of waiting gains {gain_a_day:.2} logit", (bound - x) / gain))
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

/// The enemy seen on the segments where any of `armies` stands (or that face `states`).
pub fn enemy_facing(w: &World, m: &FrontModel, armies: &BTreeSet<String>, states: &BTreeSet<u32>) -> f64 {
    m.segments
        .iter()
        .filter(|s| states.contains(&s.own_state) || s.own.iter().any(|i| w.divs.get(*i).and_then(|d| d.army.as_ref()).is_some_and(|a| armies.contains(a))))
        .map(|s| s.enemy_seen.unwrap_or(0.0))
        .sum()
}

/// Remembers the enemy facing a plan from its first reading; returns the watch for `key`.
pub fn watch(memory: &mut BTreeMap<String, (GameHour, f64)>, key: &str, now: f64, hour: GameHour) -> EnemyWatch {
    let (at, first) = *memory.entry(key.to_string()).or_insert((hour, now));
    EnemyWatch { first, now, days: (hour - at) as f64 / 24.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_waits_for_its_planning_and_executes_at_the_bound() {
        let p = Prepare::default();
        // the losing bed's shape: executed at 0.08 of a 0.3 cap
        assert!(matches!(execute_or_wait(&p, Some(0.08), None, 2.0), Go::Wait(_)));
        assert!(matches!(execute_or_wait(&p, Some(0.28), None, 2.0), Go::Execute(_)));
        // a plan's own bound
        let q = Prepare::from_plan(&serde_json::json!({"units": {"prepare": {"execute_planning": 0.2}}}), &Default::default());
        assert!(matches!(execute_or_wait(&q, Some(0.2), None, 2.0), Go::Execute(_)));
        // no read: as the plan dates it
        assert!(matches!(execute_or_wait(&p, None, None, 0.0), Go::Execute(_)));
        // a read that never rises does not hold it past the lead and a day (0.28 / 0.02 + 1)
        assert!(matches!(execute_or_wait(&p, Some(0.0), None, 14.0), Go::Wait(_)));
        assert!(matches!(execute_or_wait(&p, Some(0.0), None, 15.0), Go::Execute(_)));
    }

    #[test]
    fn an_enemy_reinforcing_faster_than_planning_pays_ends_the_wait() {
        let p = Prepare::default();
        // 0.16 logit a day from planning; the enemy doubling in two days costs 2 x ln 2 / 2 = 0.69
        let fast = EnemyWatch { first: 10.0, now: 20.0, days: 2.0 };
        assert!(matches!(execute_or_wait(&p, Some(0.1), Some(fast), 2.0), Go::Execute(_)));
        // a slow trickle (10 -> 10.5 in five days: 0.02 a day) does not
        let slow = EnemyWatch { first: 10.0, now: 10.5, days: 5.0 };
        assert!(matches!(execute_or_wait(&p, Some(0.1), Some(slow), 5.0), Go::Wait(_)));
    }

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
