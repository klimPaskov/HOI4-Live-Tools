//! Is an operation working? One assessment per operation per game day, from what a player sees.
//! It absorbs three built signals that never changed an order:
//! - the operational judge (plan_judge.rs, D5): progress against the plan's schedule, "failing past
//!   the point of no return" (the lag behind the schedule exceeds the time left) at two checks
//!   running aborts by rule; its module is private to plan_run, so the rule is restated here, same
//!   definitions (progress = each enemy's surrender progress, 1 once capitulated; schedule linear
//!   from the operation's start to its deadline);
//! - the casualty rule (plan_military.rs casualty_rule): own over enemy losses since the operation
//!   started above the plan's limit (default 2, the rule's own default) with enough losses to judge;
//! - war value (hoi4_live/analytics/war_value.py): the mean of ground, surrender, force, battles and
//!   losses in [-1, 1]; below 0 with a falling trend is losing.
//!
//! The verdict feeds the operation's abort rule (ops.rs): failing at `ABORT_CHECKS` checks running.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::core_draft::{GameHour, DAY};
use super::world::World;

/// Checks running a failing verdict must hold before the abort (plan_judge ABORT_CHECKS).
pub const ABORT_CHECKS: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnemyRead {
    pub tag: String,
    pub capitulated: bool,
    /// 0..1
    pub surrender: Option<f64>,
    pub cas_own: Option<f64>,
    pub cas_enemy: Option<f64>,
}

/// Per-enemy reads from the wars body (`wars.wars[]`) and `hoi4_war_stats {}` (relations).
pub fn enemy_reads(
    wars: Option<&Value>,
    stats: Option<&Value>,
    me: &str,
    tags: &[String],
) -> Vec<EnemyRead> {
    let rows = wars
        .and_then(|w| w["wars"]["wars"].as_array().cloned())
        .unwrap_or_default();
    tags.iter()
        .map(|tag| {
            let row = rows.iter().find(|w| {
                w["enemy"]["tag"].as_str().or_else(|| w["enemy"].as_str()) == Some(tag.as_str())
            });
            let pct = |v: &Value| v.as_f64().map(|x| if x > 1.0 { x / 100.0 } else { x });
            let losses = |who: &str| -> Option<f64> {
                let v: Vec<f64> = stats
                    .and_then(|s| s["wars"].as_array())
                    .into_iter()
                    .flatten()
                    .flat_map(|w| w["relations"].as_array().into_iter().flatten())
                    .filter(|r| {
                        let ts: Vec<&str> = r["countries"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|c| c["tag"].as_str())
                            .collect();
                        ts.contains(&me) && ts.contains(&tag.as_str())
                    })
                    .flat_map(|r| r["countries"].as_array().into_iter().flatten())
                    .filter(|c| c["tag"].as_str() == Some(who))
                    .filter_map(|c| c["casualties"].as_f64())
                    .collect();
                (!v.is_empty()).then(|| v.iter().sum())
            };
            EnemyRead {
                tag: tag.clone(),
                capitulated: row.is_some_and(|r| r["enemy_capitulated"] == json!(true)),
                surrender: row.and_then(|r| pct(&r["enemy_surrender_progress"])),
                cas_own: losses(me),
                cas_enemy: losses(tag),
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssessParams {
    /// own / enemy losses above which the exchange fails (casualty_rule default 2.0)
    pub casualty_ratio_max: f64,
    /// losses before the exchange is judged (casualty_rule default 1,000)
    pub min_losses: f64,
    /// days from the operation's start to its deadline when the row gives none: a stated
    /// modelling choice (plan `units.assess.deadline_days`, row `deadline_days`)
    pub deadline_days: i64,
}

impl Default for AssessParams {
    fn default() -> Self {
        AssessParams {
            casualty_ratio_max: 2.0,
            min_losses: 1000.0,
            deadline_days: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    OnTrack,
    Slipping,
    Failing,
}

/// The assessment's memory per operation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssessMemory {
    pub start: Option<GameHour>,
    pub base: BTreeMap<String, (f64, f64)>,
    pub last_check: Option<GameHour>,
    pub progress: f64,
    pub last_gain: Option<GameHour>,
    pub own_states_taken: usize,
    pub failing_run: u32,
    pub value_prev: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Assessment {
    pub verdict: Verdict,
    pub progress: f64,
    pub need: f64,
    pub exchange: Option<f64>,
    pub war_value: Option<f64>,
    pub failing_run: u32,
    pub reasons: Vec<String>,
    pub evidence: Value,
    /// behind its schedule with no gain (a reason to change the attack's axis or method)
    pub late: bool,
    /// losing more than the line per enemy casualty, or the war value negative and falling,
    /// with no gain (a reason to stop the attacks that bleed until something changes)
    pub bleeding: bool,
}

impl Assessment {
    /// D5: abort by rule.
    pub fn abort(&self) -> bool {
        self.verdict == Verdict::Failing && self.failing_run >= ABORT_CHECKS
    }
}

/// War value for these enemies (war_value.py's components that the picture carries).
pub fn war_value(
    w: &World,
    reads: &[EnemyRead],
    base: &BTreeMap<String, (f64, f64)>,
) -> (Option<f64>, Value) {
    let mut comp: BTreeMap<&str, f64> = BTreeMap::new();
    let tags: Vec<&str> = reads.iter().map(|r| r.tag.as_str()).collect();
    // ground: enemy states we control over the enemy's states seen, minus own states they hold
    let (mut owned, mut taken, mut lost, mut own_total) = (0.0, 0.0, 0.0, 0.0);
    for s in w.states.values() {
        if s.owner.as_deref().is_some_and(|o| tags.contains(&o)) {
            owned += 1.0;
            if w.is_own(s.id) {
                taken += 1.0;
            }
        }
        if s.owner.as_deref() == w.player.as_deref() {
            own_total += 1.0;
            if s.controller.as_deref().is_some_and(|c| tags.contains(&c)) {
                lost += 1.0;
            }
        }
    }
    if owned > 0.0 {
        comp.insert(
            "ground",
            taken / owned
                - if own_total > 0.0 {
                    lost / own_total
                } else {
                    0.0
                },
        );
    }
    let sur: Vec<f64> = reads
        .iter()
        .filter_map(|r| {
            if r.capitulated {
                Some(1.0)
            } else {
                r.surrender
            }
        })
        .collect();
    if !sur.is_empty() {
        comp.insert("surrender", sur.iter().sum::<f64>() / sur.len() as f64);
    }
    let (mut won, mut all, mut ours, mut theirs) = (0.0, 0.0, 0.0, 0.0);
    for b in &w.battles {
        let Some(win) = b.we_win else { continue };
        all += 1.0;
        if win {
            won += 1.0;
        }
        ours += (b.ours.engaged + b.ours.reserve) as f64;
        theirs += (b.theirs.engaged + b.theirs.reserve) as f64;
    }
    if all > 0.0 {
        comp.insert("battles", (2.0 * won - all) / all);
        if ours + theirs > 0.0 {
            comp.insert("force", (ours - theirs) / (ours + theirs));
        }
    }
    let (mut o, mut e) = (0.0, 0.0);
    for r in reads {
        let b = base.get(&r.tag).copied().unwrap_or((0.0, 0.0));
        o += (r.cas_own.unwrap_or(0.0) - b.0).max(0.0);
        e += (r.cas_enemy.unwrap_or(0.0) - b.1).max(0.0);
    }
    if o + e > 0.0 {
        comp.insert("losses", (e - o) / (e + o));
    }
    if !comp.contains_key("ground")
        && !comp.contains_key("surrender")
        && !comp.contains_key("losses")
    {
        return (None, json!({"missing": "ground, surrender and losses"}));
    }
    let v = comp.values().sum::<f64>() / comp.len() as f64;
    (Some(v), json!(comp))
}

/// One daily check. `start` = the hour the operation began attacking; `deadline` its deadline.
pub fn check(
    w: &World,
    reads: &[EnemyRead],
    start: GameHour,
    deadline: GameHour,
    p: &AssessParams,
    mem: &mut AssessMemory,
) -> Assessment {
    let now = w.hour;
    if mem.start != Some(start) {
        *mem = AssessMemory {
            start: Some(start),
            ..Default::default()
        };
        for r in reads {
            mem.base.insert(
                r.tag.clone(),
                (r.cas_own.unwrap_or(0.0), r.cas_enemy.unwrap_or(0.0)),
            );
        }
    }
    for r in reads {
        mem.base
            .entry(r.tag.clone())
            .or_insert((r.cas_own.unwrap_or(0.0), r.cas_enemy.unwrap_or(0.0)));
    }
    mem.last_check = Some(now);
    let prog: Vec<f64> = reads
        .iter()
        .map(|r| {
            if r.capitulated {
                1.0
            } else {
                r.surrender.unwrap_or(0.0)
            }
        })
        .collect();
    let progress = if prog.is_empty() {
        0.0
    } else {
        prog.iter().sum::<f64>() / prog.len() as f64
    };
    let taken = w
        .states
        .values()
        .filter(|s| {
            s.owner
                .as_deref()
                .is_some_and(|o| reads.iter().any(|r| r.tag == o))
                && w.is_own(s.id)
        })
        .count();
    if progress > mem.progress + 1e-6 || taken > mem.own_states_taken {
        mem.last_gain = Some(now);
    }
    mem.progress = progress;
    mem.own_states_taken = taken;
    let span = (deadline - start).max(DAY) as f64;
    let need = ((now - start) as f64 / span).clamp(0.0, 1.0);
    // the hour the schedule needed the present progress; lag behind now; time left to the deadline
    let needed_at = start as f64 + progress * span;
    let lag = now as f64 - needed_at;
    let left = (deadline - now) as f64;
    let (mut o, mut e) = (0.0, 0.0);
    for r in reads {
        let b = mem.base.get(&r.tag).copied().unwrap_or((0.0, 0.0));
        o += (r.cas_own.unwrap_or(0.0) - b.0).max(0.0);
        e += (r.cas_enemy.unwrap_or(0.0) - b.1).max(0.0);
    }
    let exchange = (o + e >= p.min_losses).then(|| o / e.max(1.0));
    let (value, comps) = war_value(w, reads, &mem.base);
    let falling = matches!((value, mem.value_prev), (Some(v), Some(pv)) if v < pv);
    let no_gain = mem.last_gain.is_none_or(|g| now - g >= DAY);
    let mut reasons = Vec::new();
    let (mut late, mut bleeding) = (false, false);
    if lag > 0.0 && lag > left && no_gain {
        late = true;
        reasons.push(format!(
            "behind the schedule by {:.1} days with {:.1} days left",
            lag / DAY as f64,
            left.max(0.0) / DAY as f64
        ));
    }
    if let Some(x) = exchange.filter(|x| *x > p.casualty_ratio_max) {
        if no_gain {
            bleeding = true;
            reasons.push(format!(
                "losing {x:.2} own per enemy casualty, above {:.2}",
                p.casualty_ratio_max
            ));
        }
    }
    if let Some(v) = value.filter(|v| *v < 0.0) {
        if falling && no_gain {
            bleeding = true;
            reasons.push(format!("war value {v:+.2} and falling"));
        }
    }
    let verdict = if !reasons.is_empty() {
        Verdict::Failing
    } else if lag > 0.0 && no_gain {
        Verdict::Slipping
    } else {
        Verdict::OnTrack
    };
    mem.failing_run = if verdict == Verdict::Failing {
        mem.failing_run + 1
    } else {
        0
    };
    mem.value_prev = value;
    Assessment {
        verdict,
        progress,
        need,
        exchange,
        war_value: value,
        failing_run: mem.failing_run,
        evidence: json!({"progress": progress, "need": need, "lag_days": lag / DAY as f64, "left_days": left / DAY as f64,
            "exchange": exchange, "war_value": value, "components": comps, "last_gain": mem.last_gain, "late": late, "bleeding": bleeding}),
        reasons,
        late,
        bleeding,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::synth;

    fn reads(sur: f64, own: f64, enemy: f64) -> Vec<EnemyRead> {
        vec![EnemyRead {
            tag: "E".into(),
            capitulated: false,
            surrender: Some(sur),
            cas_own: Some(own),
            cas_enemy: Some(enemy),
        }]
    }

    #[test]
    fn on_track_while_progress_keeps_the_schedule() {
        let mut w = synth::line(3, 72, 2.0);
        let mut m = AssessMemory::default();
        w.hour = 0;
        check(
            &w,
            &reads(0.0, 0.0, 0.0),
            0,
            30 * DAY,
            &AssessParams::default(),
            &mut m,
        );
        w.hour = 10 * DAY;
        let a = check(
            &w,
            &reads(0.4, 5000.0, 9000.0),
            0,
            30 * DAY,
            &AssessParams::default(),
            &mut m,
        );
        assert_eq!(a.verdict, Verdict::OnTrack, "{}", a.evidence);
        assert!(!a.abort());
    }

    #[test]
    fn a_lost_operation_aborts_after_two_failing_checks() {
        let mut w = synth::line(3, 72, 2.0);
        let mut m = AssessMemory::default();
        let p = AssessParams::default();
        w.hour = 0;
        check(&w, &reads(0.0, 0.0, 0.0), 0, 20 * DAY, &p, &mut m);
        // no gain at all (any rise in progress is a gain, as in plan_judge)
        w.hour = 15 * DAY;
        let a = check(&w, &reads(0.0, 30000.0, 10000.0), 0, 20 * DAY, &p, &mut m);
        assert_eq!(a.verdict, Verdict::Failing, "{}", a.evidence);
        assert!(!a.abort(), "one check is a warning");
        w.hour = 16 * DAY;
        let a = check(&w, &reads(0.0, 40000.0, 11000.0), 0, 20 * DAY, &p, &mut m);
        assert!(a.abort(), "{:?}", a.reasons);
    }

    #[test]
    fn a_gain_clears_the_run() {
        let mut w = synth::line(3, 72, 2.0);
        let mut m = AssessMemory::default();
        let p = AssessParams::default();
        w.hour = 0;
        check(&w, &reads(0.0, 0.0, 0.0), 0, 20 * DAY, &p, &mut m);
        w.hour = 15 * DAY;
        check(&w, &reads(0.0, 30000.0, 10000.0), 0, 20 * DAY, &p, &mut m);
        w.hour = 16 * DAY;
        let a = check(&w, &reads(0.3, 31000.0, 10500.0), 0, 20 * DAY, &p, &mut m);
        assert_ne!(a.verdict, Verdict::Failing);
        assert_eq!(a.failing_run, 0);
    }

    #[test]
    fn war_stats_relations_give_losses_per_enemy() {
        let wars =
            json!({"wars": {"wars": [{"enemy": {"tag": "E"}, "enemy_surrender_progress": 25.0}]}});
        let stats = json!({"wars": [{"relations": [{"countries": [{"tag": "P", "casualties": 100.0}, {"tag": "E", "casualties": 300.0}]}]}]});
        let r = enemy_reads(Some(&wars), Some(&stats), "P", &["E".to_string()]);
        assert_eq!(r[0].surrender, Some(0.25));
        assert_eq!((r[0].cas_own, r[0].cas_enemy), (Some(100.0), Some(300.0)));
    }
}
