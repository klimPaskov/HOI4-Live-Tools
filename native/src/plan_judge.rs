//! THE OPERATIONAL JUDGE (L2, builder 215, 4 Dec 2026). A judge, not a commander: it changes no
//! order. For every executing operation it compares PROGRESS with NEED on the cadence of the
//! operation's own progress count (`CHECK_HOURS`: the readings it uses change only when that count
//! runs; the judge adds one `hoi4_war_stats` read per check and is otherwise arithmetic on the
//! step's own `hoi4_wars` and `hoi4_armies` reads) and raises one feed row when the operation is
//! failing and the existing rules have not helped.
//!
//! Why: w189a (West 1940) held 0 of France's 398 victory points at W+27.5 and 10 at W+34.9, own
//! casualties 95,718 against 62,866, the checkpoint that says "revise" stayed overdue and nothing
//! reacted; four scored West legs failed the same way and only engineers reacted, between legs.
//!
//! NEED comes only from the plan's own rows: the operation starts executing at S (`op:<id>:exec`);
//! `success.capitulated_by` is its deadline D; `opening.deadline_days` are its earlier milestones
//! (an enemy out by S + days); `success.casualty_ratio` is the exchange it counts on;
//! `surrender_limit` (else the game's base limit) is where an enemy gives up. The schedule is
//! piecewise linear through (S, 0), each milestone (its enemy's share), and (D, 1).
//!
//! PROGRESS: each primary enemy's share (the game's own size of it: its states at the first check)
//! times its surrender progress (the game's share of its own limit, 0..1), 1 once capitulated. A primary enemy is
//! one this operation lists before any other running operation does (op_lowlands lists Belgium
//! first, so Belgium is op_lowlands' and not op_france's). A GAIN is progress up, an enemy state
//! fewer under enemy control, or a capitulation.
//!
//! VERDICT at each check:
//! - nothing is due before the plan's first milestone (its shortest lead from S, else the existing
//!   line rule's `stall_days`): "not started yet" is never failing;
//! - `slipping`: behind the schedule (lag > 0: the time the schedule needed the present progress
//!   lies behind now) and no gain since the previous check;
//! - `failing`: slipping, the existing rule cannot still help in time, and one of: the lag is
//!   larger than the time left to the deadline (at the plan's own pace the deadline is lost); a
//!   milestone is overdue by more than the lead the plan gave it; the exchange since S is below
//!   parity and below the plan's own `casualty_ratio` at this check and the one before (a trend,
//!   not one battle).
//! - The existing rule it names first: the operation's next line, due `stall_days` after the last
//!   gain on its line (`op:<id>:moved`). While that rule is due before the point of no return
//!   (the hour at which the lag would equal the time left), the judge waits for it.
//! - An operation the plan holds (`judge.off`, `hold: true`) is never failing.
//!
//! EVENTS (one row shape, [`row`]): `operation_failing` raised once, `updated` when its severity
//! changes, `cleared` when a gain came and the verdict left failing, or the operation ended;
//! `operation_stalled_orders` when formations of the running operation stand two checks running
//! with no executable order (no battle-plan order, or an order not executing; strike formations,
//! which the strike engine moves without a plan, and holds, which never execute, need only an
//! order), cleared when they have one again.
//!
//! State: done-memory keys `op:<id>:judge:*` (integers; shares in millionths), so a restart resumes
//! with its casualty baseline.

use super::super::{GameHour, State, Tools, DAY};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The feed kinds this judge notes.
pub(crate) const OPERATION_FAILING: &str = crate::watch::OPERATION_FAILING;
pub(crate) const OPERATION_STALLED_ORDERS: &str = crate::watch::OPERATION_STALLED_ORDERS;

/// The row schema version (bumped when a field changes meaning).
pub(crate) const ROW_SCHEMA: i64 = 1;

const MILLI: f64 = 1_000_000.0;

/// The failing reasons, in the bit order of `Memory::reasons_raised`.
const REASONS: [&str; 3] = [
    "behind the plan's schedule by more than the time left to its deadline",
    "a milestone of the plan is overdue by more than the lead the plan gave it",
    "losing more men than the enemy at two checks running, below the exchange the plan counts on",
];

/// One enemy of the operation as read at a check.
#[derive(Clone, Debug, Default)]
pub(crate) struct Enemy {
    pub tag: String,
    pub capitulated: bool,
    pub surrender: Option<f64>,
    pub limit: f64,
    pub states_controlled: Option<i64>,
    pub states_owned: Option<i64>,
    pub cas_own: Option<f64>,
    pub cas_enemy: Option<f64>,
    /// the hour our war with it began (`hoi4_war_stats` relation `since`), when read
    pub since: Option<GameHour>,
}

/// One formation army of the operation as read at a check.
#[derive(Clone, Debug, Default)]
pub(crate) struct Army {
    pub name: String,
    pub divisions: i64,
    pub orders: i64,
    pub executing: bool,
    /// `strike` (no battle plan by design) or `hold` (never executes): an order is enough
    pub order_only: bool,
    pub org: Option<f64>,
    pub supply: Option<f64>,
}

/// What the plan says the operation needs (all from its own row).
#[derive(Clone, Debug, Default)]
pub(crate) struct Spec {
    pub id: String,
    /// the plan's clock: the declaration its `execute_on` waited for, else its first executing hour
    pub start: GameHour,
    /// what `start` is (`declaration of <TAG>` or `execution`), shown in the evidence
    pub clock: String,
    /// the operation's own (primary) enemies as the plan lists them; fixed at the first check,
    /// read or not (w215a: op_lowlands executed 30 hours before its declarations, read no enemy
    /// at its first check and counted none for the rest of the leg)
    pub enemies: Vec<String>,
    pub deadline: Option<GameHour>,
    /// (enemy, due hour)
    pub milestones: Vec<(String, GameHour)>,
    pub casualty_need: Option<f64>,
    pub stall_days: i64,
    /// the last gain on the operation's line as the line rule counts it (`op:<id>:moved`)
    pub moved: Option<GameHour>,
    /// lines the operation drew so far (`op:<id>:line`)
    pub lines: Option<i64>,
    /// the plan checkpoint this operation's outcome is judged by (id, by, else)
    pub checkpoint: Option<Value>,
    /// why the plan holds the operation (never failing then)
    pub held: Option<String>,
}

/// The judge's memory of one operation (persisted as done keys).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Memory {
    pub checks: i64,
    pub last_check: GameHour,
    /// the casualty baselines summed (own, enemy) over the enemies read so far
    pub base_own: f64,
    pub base_enemy: f64,
    /// per enemy (own, enemy) casualties at the plan's clock start: 0 for a war that began at or
    /// after it, else the first reading
    pub base: BTreeMap<String, (f64, f64)>,
    /// the operation's enemies fixed at the first check (tag -> states owned at its first
    /// reading; 0 = listed, not read at war yet)
    pub weights: BTreeMap<String, i64>,
    pub progress: f64,
    pub enemy_states: i64,
    pub capitulated: i64,
    pub last_gain: Option<GameHour>,
    pub costly_before: bool,
    pub raised: Option<GameHour>,
    pub severity: i64,
    pub progress_at_raise: f64,
    /// the reasons (bits in `REASONS` order) and overdue milestones last raised or updated
    pub reasons_raised: i64,
    pub overdue_raised: i64,
    pub stalled_seen: BTreeMap<String, GameHour>,
    pub stalled_raised: bool,
    /// the plan's clock start once a declaration was read (kept: a relation may vanish after a
    /// capitulation)
    pub clock: Option<GameHour>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    OnTrack,
    Slipping,
    Failing,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::OnTrack => "on_track",
            Verdict::Slipping => "slipping",
            Verdict::Failing => "failing",
        }
    }
}

/// What one check found.
#[derive(Clone, Debug)]
pub(crate) struct Judgement {
    pub verdict: Verdict,
    /// the evidence (the same object the rows carry)
    pub evidence: Value,
    /// rows to note: (kind, urgent, row)
    pub rows: Vec<(&'static str, bool, Value)>,
}

fn days(h: GameHour) -> f64 {
    h as f64 / DAY as f64
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// The schedule's points: (hour, share needed by then).
fn schedule(spec: &Spec, weights: &BTreeMap<String, i64>) -> Vec<(GameHour, f64)> {
    let total: i64 = weights.values().sum::<i64>().max(1);
    let mut pts = vec![(spec.start, 0.0)];
    let mut ms: Vec<&(String, GameHour)> = spec
        .milestones
        .iter()
        .filter(|(t, h)| weights.contains_key(t) && *h > spec.start)
        .collect();
    ms.sort_by_key(|(_, h)| *h);
    let mut cum = 0.0;
    for (t, h) in ms {
        if spec.deadline.is_some_and(|d| *h >= d) {
            continue;
        }
        cum += weights[t] as f64 / total as f64;
        pts.push((*h, cum.min(1.0)));
    }
    if let Some(d) = spec.deadline {
        pts.push((d, 1.0));
    }
    pts
}

/// The hour by which the schedule needed `p` (None without a deadline).
fn needed_by(pts: &[(GameHour, f64)], p: f64) -> Option<GameHour> {
    if pts.len() < 2 {
        return None;
    }
    for w in pts.windows(2) {
        let ((h0, p0), (h1, p1)) = (w[0], w[1]);
        if p <= p1 {
            if p1 <= p0 {
                return Some(h1);
            }
            let f = ((p - p0) / (p1 - p0)).clamp(0.0, 1.0);
            return Some(h0 + ((h1 - h0) as f64 * f).round() as GameHour);
        }
    }
    pts.last().map(|x| x.0)
}

fn need_at(pts: &[(GameHour, f64)], now: GameHour) -> Option<f64> {
    if pts.len() < 2 {
        return None;
    }
    for w in pts.windows(2) {
        let ((h0, p0), (h1, p1)) = (w[0], w[1]);
        if now <= h1 {
            if h1 <= h0 {
                return Some(p1);
            }
            let f = ((now - h0) as f64 / (h1 - h0) as f64).clamp(0.0, 1.0);
            return Some(p0 + (p1 - p0) * f);
        }
    }
    Some(1.0)
}

/// One check of one executing operation. Pure: the replay harness feeds it recorded readings.
pub(crate) fn judge(
    spec: &Spec,
    enemies: &[Enemy],
    armies: &[Army],
    now: GameHour,
    mem: &mut Memory,
) -> Judgement {
    let first = mem.checks == 0;
    // the operation's enemies are fixed at its first check, from the plan's list (an enemy another
    // operation finishes later is not this one's gain: w189a, Belgium fell to op_lowlands at
    // W+15.6); one not at war yet is listed with weight 0 and weighed at its first reading
    if first {
        let listed: Vec<String> = if spec.enemies.is_empty() {
            enemies.iter().map(|e| e.tag.clone()).collect()
        } else {
            spec.enemies.clone()
        };
        for t in listed {
            mem.weights.insert(t, 0);
        }
    }
    let enemies: Vec<Enemy> = enemies
        .iter()
        .filter(|e| mem.weights.contains_key(&e.tag))
        .cloned()
        .collect();
    let enemies = &enemies[..];
    for e in enemies {
        if let Some(w) = mem.weights.get_mut(&e.tag) {
            if *w == 0 {
                *w = e.states_owned.unwrap_or(1).max(1);
            }
        }
        // the exchange counts from the plan's clock: a war that began at or after it counts whole
        mem.base.entry(e.tag.clone()).or_insert_with(|| {
            if e.since.is_some_and(|s| s >= spec.start) {
                (0.0, 0.0)
            } else {
                (e.cas_own.unwrap_or(0.0), e.cas_enemy.unwrap_or(0.0))
            }
        });
    }
    mem.base_own = mem.base.values().map(|b| b.0).sum();
    mem.base_enemy = mem.base.values().map(|b| b.1).sum();
    let base = mem.base.clone();
    let base_of = |e: &Enemy| base.get(&e.tag).copied().unwrap_or_default();
    let own: f64 = enemies.iter().filter_map(|e| e.cas_own).sum();
    let foe: f64 = enemies.iter().filter_map(|e| e.cas_enemy).sum();
    let read = mem.weights.values().filter(|w| **w > 0).count() as i64;
    let total: i64 = mem.weights.values().sum::<i64>().max(1);
    let share = |e: &Enemy| -> f64 {
        if e.capitulated {
            return 1.0;
        }
        // hoi4_wars' enemy_surrender_progress is already the share of the enemy's own limit (1
        // is the capitulation: surrender.rs). Divided by the limit again it read 1.0 for France
        // at 0.50 in pr193c (limit 0.3): 'on_track, progress 1.0 of 0.72' through the stall week
        // from 06.09, while the last week took +0.007 for 40,700 own casualties.
        e.surrender.unwrap_or(0.0).clamp(0.0, 1.0)
    };
    let progress: f64 = enemies
        .iter()
        .map(|e| share(e) * mem.weights.get(&e.tag).copied().unwrap_or(1) as f64)
        .sum::<f64>()
        / total as f64
        + 0.0; // never -0.0 (an empty sum)
    let enemy_states: i64 = enemies.iter().filter_map(|e| e.states_controlled).sum();
    let capitulated = enemies.iter().filter(|e| e.capitulated).count() as i64;
    let gain = !first
        && (progress > mem.progress + 1e-6
            || enemy_states < mem.enemy_states
            || capitulated > mem.capitulated);
    if gain || mem.last_gain.is_none() {
        mem.last_gain = Some(if gain { now } else { spec.start });
    }

    // the schedule
    let pts = schedule(spec, &mem.weights);
    let need = need_at(&pts, now);
    // a gain keeps pace when it took at least what the schedule asked for since the last check
    let asked = match (need, need_at(&pts, mem.last_check.max(spec.start))) {
        (Some(n), Some(p)) if !first => n - p,
        _ => 0.0,
    };
    let kept_pace = gain && progress - mem.progress + 1e-9 >= asked;
    let by = needed_by(&pts, progress);
    let lag = by.map(|b| now - b);
    let left = spec.deadline.map(|d| d - now);
    let last_gain = mem.last_gain.unwrap_or(spec.start);
    // the plan's first milestone, else the line rule's own stall time (never past the deadline)
    let first_due = spec
        .milestones
        .iter()
        .filter(|(t, h)| mem.weights.contains_key(t) && *h > spec.start)
        .map(|(_, h)| *h)
        .min()
        .unwrap_or(spec.start + spec.stall_days * DAY)
        .min(spec.deadline.unwrap_or(GameHour::MAX));
    let started_due = now >= first_due;
    // without a deadline: behind once the line rule's own stall time passes with no gain
    let behind = match lag {
        Some(l) => l > 0,
        None => now - last_gain >= spec.stall_days * DAY,
    };
    // nothing is judged before one of its enemies is read at war (progress unknown, not 0)
    let slipping = read > 0 && started_due && behind && !kept_pace && progress < 1.0;

    // the exchange since S
    let d_own = own - enemies.iter().map(|e| base_of(e).0).sum::<f64>();
    let d_foe = foe - enemies.iter().map(|e| base_of(e).1).sum::<f64>();
    let ratio = (d_own > 0.0).then_some(d_foe / d_own);
    let parity = spec.casualty_need.map_or(1.0, |n| n.min(1.0));
    let costly_now = ratio.is_some_and(|r| r < parity);
    let costly = costly_now && mem.costly_before;

    // overdue milestones (by more than the lead the plan gave them)
    let overdue: Vec<Value> = spec
        .milestones
        .iter()
        .filter(|(t, h)| {
            let lead = h - spec.start;
            mem.weights.contains_key(t)
                && lead > 0
                && now - h > lead
                && !enemies.iter().any(|e| &e.tag == t && e.capitulated)
        })
        .map(|(t, h)| json!({"enemy": t, "due_day": round2(days(h - spec.start)), "overdue_days": round2(days(now - h))}))
        .collect();

    // the existing rule and the point of no return
    let rule_due = spec.moved.unwrap_or(last_gain).max(spec.start) + spec.stall_days * DAY;
    let no_return = match (spec.deadline, by) {
        (Some(d), Some(b)) => Some((d + b) / 2),
        _ => None,
    };
    let rule_can_help = rule_due > now && no_return.is_none_or(|n| rule_due <= n);
    let cannot_absorb = matches!((lag, left), (Some(l), Some(r)) if l > r);
    let holds = [cannot_absorb, !overdue.is_empty(), costly];
    let reasons: Vec<&str> = REASONS
        .iter()
        .zip(holds)
        .filter(|(_, h)| *h)
        .map(|(r, _)| *r)
        .collect();
    let mask: i64 = holds
        .iter()
        .enumerate()
        .filter(|(_, h)| **h)
        .map(|(i, _)| 1 << i)
        .sum();
    let held = spec.held.is_some();
    let failing = !held && slipping && !rule_can_help && !reasons.is_empty();
    let verdict = if held || !slipping {
        Verdict::OnTrack
    } else if failing {
        Verdict::Failing
    } else {
        Verdict::Slipping
    };
    let severity = if !failing {
        0
    } else if cannot_absorb || left.is_some_and(|l| l <= 0) {
        2
    } else {
        1
    };

    // formations without an executable order
    let mut stuck = Vec::new();
    for a in armies.iter().filter(|a| a.divisions > 0) {
        let ok = a.orders > 0 && (a.order_only || a.executing);
        if ok {
            mem.stalled_seen.remove(&a.name);
        } else {
            let since = *mem.stalled_seen.entry(a.name.clone()).or_insert(now);
            if since < now {
                stuck.push(
                    json!({"army": a.name, "divisions": a.divisions, "orders": a.orders,
                    "executing": a.executing, "since_day": round2(days(since - spec.start))}),
                );
            }
        }
    }
    mem.stalled_seen
        .retain(|n, _| armies.iter().any(|a| &a.name == n && a.divisions > 0));
    let divs: i64 = armies.iter().map(|a| a.divisions).sum();
    let exec_divs: i64 = armies
        .iter()
        .filter(|a| a.executing)
        .map(|a| a.divisions)
        .sum();
    let mean = |f: &dyn Fn(&Army) -> Option<f64>| -> Option<f64> {
        let (s, n) = armies
            .iter()
            .filter_map(|a| f(a).map(|v| (v * a.divisions as f64, a.divisions)))
            .fold((0.0, 0), |(s, n), (v, d)| (s + v, n + d));
        (n > 0).then(|| round2(s / n as f64))
    };

    let evidence = json!({
        "day": round2(days(now - spec.start)),
        "clock": {"start_hour": spec.start, "from": spec.clock},
        "enemies_read": read,
        "progress": round2(progress),
        "need": need.map(round2),
        "lag_days": lag.map(|l| round2(days(l))),
        "days_left": left.map(|l| round2(days(l))),
        "days_since_gain": round2(days(now - last_gain)),
        "kept_pace": kept_pace,
        "enemies": enemies.iter().map(|e| json!({"tag": e.tag, "share": round2(share(e)),
            "surrender": e.surrender.map(round2), "limit": e.limit, "capitulated": e.capitulated,
            "states_controlled": e.states_controlled, "war_since_hour": e.since,
            "casualties_since_start": {"own": (e.cas_own.unwrap_or(0.0) - base_of(e).0).round(),
                "enemy": (e.cas_enemy.unwrap_or(0.0) - base_of(e).1).round()}})).collect::<Vec<_>>(),
        "casualties_since_start": {"own": d_own.round(), "enemy": d_foe.round(),
            "ratio": ratio.map(round2), "plan_needs": spec.casualty_need},
        "casualty_trend": if costly { "below parity at two checks" } else if costly_now { "below parity at this check" } else { "not below parity" },
        "milestones_overdue": overdue,
        "divisions": divs,
        "share_executing": (divs > 0).then(|| round2(exec_divs as f64 / divs as f64)),
        "organisation_mean": mean(&|a: &Army| a.org),
        "supply_mean": mean(&|a: &Army| a.supply),
        "stuck_formations": stuck,
        "expected_rule": {"rule": "next line after stall_days without a gain on the line",
            "stall_days": spec.stall_days, "due_day": round2(days(rule_due - spec.start)),
            "can_still_help": rule_can_help,
            "point_of_no_return_day": no_return.map(|n| round2(days(n - spec.start)))},
        "tried": {"lines_drawn": spec.lines, "last_line_gain_day": spec.moved.map(|m| round2(days(m - spec.start)))},
        "reasons": reasons,
    });

    let mut rows = Vec::new();
    let sev_word = |s: i64| if s >= 2 { "critical" } else { "high" };
    if failing {
        if mem.raised.is_none() {
            mem.raised = Some(now);
            mem.progress_at_raise = progress;
            mem.severity = severity;
            mem.reasons_raised = mask;
            mem.overdue_raised = overdue.len() as i64;
            rows.push((
                OPERATION_FAILING,
                true,
                row(
                    OPERATION_FAILING,
                    "raised",
                    spec,
                    verdict,
                    sev_word(severity),
                    now,
                    mem.raised,
                    &evidence,
                ),
            ));
        } else if severity != mem.severity
            || mask & !mem.reasons_raised != 0
            || overdue.len() as i64 > mem.overdue_raised
        {
            // worse: the severity changed, a reason joined, or another milestone fell overdue
            mem.severity = severity;
            mem.reasons_raised |= mask;
            mem.overdue_raised = mem.overdue_raised.max(overdue.len() as i64);
            rows.push((
                OPERATION_FAILING,
                true,
                row(
                    OPERATION_FAILING,
                    "updated",
                    spec,
                    verdict,
                    sev_word(severity),
                    now,
                    mem.raised,
                    &evidence,
                ),
            ));
        }
    } else if mem.raised.is_some()
        && (progress >= 1.0
            || (verdict != Verdict::Failing && (kept_pace || lag.is_some_and(|l| l <= 0))))
    {
        rows.push((
            OPERATION_FAILING,
            false,
            row(
                OPERATION_FAILING,
                "cleared",
                spec,
                verdict,
                "info",
                now,
                mem.raised,
                &evidence,
            ),
        ));
        mem.raised = None;
        mem.severity = 0;
        mem.reasons_raised = 0;
        mem.overdue_raised = 0;
    }
    if !stuck.is_empty() && !mem.stalled_raised {
        mem.stalled_raised = true;
        rows.push((
            OPERATION_STALLED_ORDERS,
            true,
            row(
                OPERATION_STALLED_ORDERS,
                "raised",
                spec,
                verdict,
                "high",
                now,
                Some(now),
                &evidence,
            ),
        ));
    } else if stuck.is_empty() && mem.stalled_raised {
        mem.stalled_raised = false;
        rows.push((
            OPERATION_STALLED_ORDERS,
            false,
            row(
                OPERATION_STALLED_ORDERS,
                "cleared",
                spec,
                verdict,
                "info",
                now,
                None,
                &evidence,
            ),
        ));
    }

    mem.checks += 1;
    mem.last_check = now;
    mem.progress = progress;
    mem.enemy_states = enemy_states;
    mem.capitulated = capitulated;
    mem.costly_before = costly_now;
    Judgement {
        verdict,
        evidence,
        rows,
    }
}

/// The one row shape every consumer reads (the campaign reviewer, the player, the companion, the
/// monitor). Fields: schema, kind, state (raised | updated | cleared), operation, verdict
/// (on_track | slipping | failing), severity (info | high | critical), game_hour, since_hour (the
/// raise), day (game days since the operation began executing), checkpoint ({id, by, else} or
/// null), summary (one plain sentence), evidence (see `judge`), source ("operational_judge").
#[allow(clippy::too_many_arguments)]
pub(crate) fn row(
    kind: &str,
    st: &str,
    spec: &Spec,
    verdict: Verdict,
    severity: &str,
    now: GameHour,
    since: Option<GameHour>,
    ev: &Value,
) -> Value {
    let summary = if kind == OPERATION_STALLED_ORDERS {
        format!(
            "operation {}: {} formation(s) with no executable order",
            spec.id,
            ev["stuck_formations"].as_array().map_or(0, Vec::len)
        )
    } else {
        format!(
            "operation {} day {}: progress {} against {} needed, {} days behind, {} days left, exchange {} since it began; {}",
            spec.id,
            ev["day"],
            ev["progress"],
            ev["need"],
            ev["lag_days"],
            ev["days_left"],
            ev["casualties_since_start"]["ratio"],
            if st == "cleared" { "progress recovered".to_string() } else {
                ev["reasons"].as_array().map_or(String::new(), |r| r.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "))
            }
        )
    };
    json!({
        "schema": ROW_SCHEMA,
        "kind": kind,
        "state": st,
        "operation": spec.id,
        "verdict": verdict.word(),
        "severity": severity,
        "game_hour": now,
        "since_hour": since,
        "day": ev["day"],
        "checkpoint": spec.checkpoint,
        "summary": summary,
        "evidence": ev,
        "source": "operational_judge",
    })
}

// ---------------------------------------------------------------------------------------------
// The adapter: builds the readings from the step's own reads and persists the memory.

fn k(id: &str, what: &str) -> String {
    format!("op:{id}:judge:{what}")
}

fn load(state: &State, id: &str) -> Memory {
    let g = |w: &str| state.done.get(&k(id, w)).copied();
    let mut m = Memory {
        checks: g("checks").unwrap_or(0),
        last_check: g("last").unwrap_or(0),
        base_own: g("base_own").unwrap_or(0) as f64,
        base_enemy: g("base_enemy").unwrap_or(0) as f64,
        progress: g("progress").unwrap_or(0) as f64 / MILLI,
        enemy_states: g("enemy_states").unwrap_or(0),
        capitulated: g("capitulated").unwrap_or(0),
        last_gain: g("gain"),
        costly_before: g("costly").unwrap_or(0) == 1,
        raised: g("raised"),
        severity: g("severity").unwrap_or(0),
        progress_at_raise: g("raise_progress").unwrap_or(0) as f64 / MILLI,
        stalled_raised: g("stalled").unwrap_or(0) == 1,
        reasons_raised: g("rmask").unwrap_or(0),
        overdue_raised: g("odue").unwrap_or(0),
        clock: g("clock"),
        ..Memory::default()
    };
    let wp = k(id, "w:");
    let sp = k(id, "s:");
    let bp = k(id, "b:");
    let cp = k(id, "c:");
    for (key, v) in state.done.iter() {
        if let Some(t) = key.strip_prefix(&wp) {
            m.weights.insert(t.to_string(), *v);
        } else if let Some(a) = key.strip_prefix(&sp) {
            m.stalled_seen.insert(a.to_string(), *v);
        } else if let Some(t) = key.strip_prefix(&bp) {
            m.base.entry(t.to_string()).or_default().0 = *v as f64;
        } else if let Some(t) = key.strip_prefix(&cp) {
            m.base.entry(t.to_string()).or_default().1 = *v as f64;
        }
    }
    // a memory from before the per-enemy baselines: the totals stand for the enemies read then
    if m.base.is_empty() && m.checks > 0 {
        if let Some(t) = m.weights.keys().next().cloned() {
            m.base.insert(
                t,
                (
                    g("base_own").unwrap_or(0) as f64,
                    g("base_enemy").unwrap_or(0) as f64,
                ),
            );
        }
    }
    m
}

fn save(state: &mut State, id: &str, m: &Memory) {
    let pre = format!("op:{id}:judge:");
    state.done.retain(|key, _| !key.starts_with(&pre));
    let mut put = |w: &str, v: i64| {
        state.done.insert(k(id, w), v);
    };
    put("checks", m.checks);
    put("last", m.last_check);
    put("base_own", m.base_own.round() as i64);
    put("base_enemy", m.base_enemy.round() as i64);
    put("progress", (m.progress * MILLI).round() as i64);
    put("enemy_states", m.enemy_states);
    put("capitulated", m.capitulated);
    put("costly", m.costly_before as i64);
    put("severity", m.severity);
    put(
        "raise_progress",
        (m.progress_at_raise * MILLI).round() as i64,
    );
    put("stalled", m.stalled_raised as i64);
    put("rmask", m.reasons_raised);
    put("odue", m.overdue_raised);
    if let Some(g) = m.last_gain {
        put("gain", g);
    }
    if let Some(r) = m.raised {
        put("raised", r);
    }
    if let Some(c) = m.clock {
        put("clock", c);
    }
    for (t, w) in &m.weights {
        state.done.insert(k(id, &format!("w:{t}")), *w);
    }
    for (a, h) in &m.stalled_seen {
        state.done.insert(k(id, &format!("s:{a}")), *h);
    }
    for (t, (o, e)) in &m.base {
        state
            .done
            .insert(k(id, &format!("b:{t}")), o.round() as i64);
        state
            .done
            .insert(k(id, &format!("c:{t}")), e.round() as i64);
    }
}

/// The enemies an operation counts as its own: those it lists, at war with us, minus those
/// another running operation lists earlier (an enemy shared by two operations is the one's that
/// names it first in its `enemies`, ties to the earlier operation in the plan).
pub(crate) fn primary_enemies(
    op: &Value,
    index: usize,
    running: &[(usize, &Value)],
) -> Vec<String> {
    let mine = super::strings(op, "enemies");
    mine.iter()
        .enumerate()
        .filter(|(pos, tag)| {
            !running.iter().any(|(j, other)| {
                *j != index && {
                    let theirs = super::strings(other, "enemies");
                    theirs
                        .iter()
                        .position(|t| t == *tag)
                        .is_some_and(|p| p < *pos || (p == *pos && *j < index))
                }
            })
        })
        .map(|(_, t)| t.clone())
        .collect()
}

/// The plan's own need for an operation (see the module notes).
pub(crate) fn spec_of(
    plan: &Value,
    op: &Value,
    id: &str,
    start: GameHour,
    enemies: &[String],
) -> Spec {
    let date = |v: &Value| v.as_str().and_then(crate::plan_predicate::date_hour);
    let milestones = op["opening"]["deadline_days"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(t, d)| {
                    d.as_f64()
                        .map(|d| (t.clone(), start + (d * DAY as f64).round() as GameHour))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let checkpoint = super::list(plan, "checkpoints")
        .iter()
        .filter(|c| {
            let musts = c["must"].to_string();
            enemies
                .iter()
                .any(|e| musts.contains(&format!("capitulated:{e}")))
                && date(&c["by"]).is_some_and(|b| b >= start)
        })
        .min_by_key(|c| date(&c["by"]))
        .map(|c| json!({"id": c["id"], "by": c["by"], "else": c["else"]}));
    let held = if op["judge"]["off"] == json!(true) || op["hold"] == json!(true) {
        Some(
            op["judge"]["why"]
                .as_str()
                .or(op["hold_why"].as_str())
                .unwrap_or("the plan holds this operation")
                .to_string(),
        )
    } else {
        None
    };
    Spec {
        id: id.to_string(),
        start,
        deadline: date(&op["success"]["capitulated_by"]),
        milestones,
        casualty_need: op["success"]["casualty_ratio"].as_f64(),
        stall_days: op["stall_days"].as_i64().unwrap_or(super::STALL_DAYS),
        moved: None,
        lines: None,
        checkpoint,
        held,
        clock: String::new(),
        enemies: enemies.to_vec(),
    }
}

/// The enemy readings from `hoi4_wars` (`wars.wars[]`) and `hoi4_war_stats`.
pub(crate) fn enemies_of(
    op: &Value,
    tags: &[String],
    wars: &Value,
    stats: &Value,
    me: &str,
) -> Vec<Enemy> {
    let rows = wars["wars"]["wars"].as_array().cloned().unwrap_or_default();
    tags.iter()
        .filter_map(|tag| {
            let row = rows.iter().find(|w| {
                w["enemy"]["tag"].as_str().or_else(|| w["enemy"].as_str()) == Some(tag.as_str())
            })?;
            let pct = |v: &Value| v.as_f64().map(|x| if x > 1.0 { x / 100.0 } else { x });
            // a pair relation's casualties are what each side LOST in it (w215a: POL 185,197
            // against our 10,441 after the 1939 campaign; HOL 32,599 against our 3,332)
            let losses = |who: &str| -> Option<f64> {
                let v: Vec<f64> = relations(stats, me, tag)
                    .flat_map(|r| r["countries"].as_array().into_iter().flatten())
                    .filter(|c| c["tag"].as_str() == Some(who))
                    .filter_map(|c| c["casualties"].as_f64())
                    .collect();
                (!v.is_empty()).then(|| v.iter().sum::<f64>())
            };
            Some(Enemy {
                tag: tag.clone(),
                capitulated: row["enemy_capitulated"] == json!(true),
                surrender: pct(&row["enemy_surrender_progress"]),
                limit: op["surrender_limit"][tag.as_str()]
                    .as_f64()
                    .unwrap_or(super::BASE_SURRENDER_LIMIT),
                states_controlled: row["enemy_land"]["states_controlled"].as_i64(),
                states_owned: row["enemy_land"]["states_owned"].as_i64(),
                cas_own: losses(me),
                cas_enemy: losses(tag),
                since: war_since(stats, me, tag),
            })
        })
        .collect()
}

/// The pair relations (me, tag) of `hoi4_war_stats`.
fn relations<'a>(stats: &'a Value, me: &'a str, tag: &'a str) -> impl Iterator<Item = &'a Value> {
    stats["wars"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|w| w["relations"].as_array().into_iter().flatten())
        .filter(move |r| {
            let ts: Vec<&str> = r["countries"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["tag"].as_str())
                .collect();
            ts.contains(&me) && ts.contains(&tag)
        })
}

/// The hour our war with `tag` began (the relation's `since`), when `hoi4_war_stats` reads it.
pub(crate) fn war_since(stats: &Value, me: &str, tag: &str) -> Option<GameHour> {
    relations(stats, me, tag)
        .filter_map(|r| r["since"]["raw"].as_i64().or_else(|| r["since"].as_i64()))
        .min()
}

/// THE PLAN'S CLOCK for an operation (pure): the hour the plan meant it to attack. Its own
/// `opening.deadline_days` count from the day each war began, and its `execute_on` names the
/// war it waits for (`at_war_with:<TAG>`), so the clock is the declaration of that war when it
/// was read and began after the operation was primed (a war already running before is not its
/// trigger), else the first declaration of one of its own enemies after it was primed, else its
/// first executing hour (`exec`). w215a: op_france executed 3.6 days after the declaration its
/// `execute_on` waited for; judged from that hour its LUX milestone (4 days) came due 3.6 days
/// late and the raise came at W+12.2 where the replay, on the declaration, said W+9.8.
pub(crate) fn clock_start(
    op: &Value,
    tags: &[String],
    exec: GameHour,
    primed: Option<GameHour>,
    since: &dyn Fn(&str) -> Option<GameHour>,
) -> (GameHour, String) {
    let after = |h: GameHour| primed.is_none_or(|p| h >= p);
    let text = op["execute_on"].to_string();
    let trigger = text
        .split("at_war_with:")
        .skip(1)
        .filter_map(|rest| {
            let tag: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            since(&tag).filter(|h| after(*h)).map(|h| (h, tag))
        })
        .min();
    let own = || {
        tags.iter()
            .filter_map(|t| since(t).filter(|h| after(*h)).map(|h| (h, t.clone())))
            .min()
    };
    match trigger.or_else(own) {
        Some((h, tag)) => (h, format!("declaration of {tag}")),
        None => (exec, "execution".to_string()),
    }
}

/// The formation armies from `hoi4_armies` (game names through the layout binding).
fn armies_of(state: &State, op: &Value, roster: &Value) -> Vec<Army> {
    super::list(op, "formations")
        .iter()
        .filter_map(|f| {
            let hint = super::text(&f["army"]);
            let name = super::name_of(state, roster, hint);
            let row = super::army_row(roster, &name)?;
            let num = |keys: &[&str]| keys.iter().find_map(|k| row[*k].as_f64());
            // a line army fights under its group's battle plan (it has no orders of its own)
            let carrier = if f["role"] == json!("line") {
                super::group_of(roster, &name).unwrap_or_else(|| name.clone())
            } else {
                name.clone()
            };
            let mut orders = super::orders(roster, &carrier).len() as i64;
            let mut executing = super::executing(roster, &carrier);
            if carrier != name {
                orders += super::orders(roster, &name).len() as i64;
                executing |= super::executing(roster, &name);
            }
            Some(Army {
                divisions: row["divisions"].as_i64().unwrap_or(0),
                orders,
                executing,
                order_only: f["drive"] == json!("strike") || f["role"] == json!("hold"),
                org: num(&["organisation_mean", "organisation"]),
                supply: num(&["supply_mean", "supply"]),
                name,
            })
        })
        .collect()
}

/// The verdict line in `op_notes` (`judge:<op>`).
pub(crate) fn note(id: &str, j: &Judgement) -> String {
    let ev = &j.evidence;
    if ev["enemies_read"] == json!(0) {
        return format!(
            "judge {id}: not judged: none of its enemies is read at war yet (day {})",
            ev["day"]
        );
    }
    format!(
        "judge {id}: {} (progress {} of {} needed, {} days behind, day {} from the {})",
        j.verdict.word(),
        ev["progress"],
        ev["need"],
        ev["lag_days"],
        ev["day"],
        ev["clock"]["from"].as_str().unwrap_or("?")
    )
}

/// The judge's turn inside the operation step: every executing operation whose check is due.
/// Changes no order; notes rows to the feed and the operation's verdict to `op_notes`.
/// D5 (c9 round 5): how many judge checks running an operation must read failing past its point
/// of no return before the executor aborts it by rule (the check that says so first, and one
/// more: the decision's "stays failing for one more check").
pub(crate) const ABORT_CHECKS: i64 = 2;

/// D5: this check reads the operation failing PAST ITS POINT OF NO RETURN: the deadline is lost
/// at the plan's own pace (the lag is larger than the time left), or the point of no return the
/// judge computed lies behind it. A failing verdict on a milestone or the exchange alone, with
/// the point of no return still ahead, is a warning the operation can recover from (the judge's
/// own regression set has such an operation that recovered). Pure.
pub(crate) fn past_no_return(j: &Judgement) -> bool {
    if j.verdict != Verdict::Failing {
        return false;
    }
    let lost = j.evidence["reasons"]
        .as_array()
        .is_some_and(|r| r.iter().any(|x| x.as_str() == Some(REASONS[0])));
    let day = j.evidence["day"].as_f64();
    let pnr = j.evidence["expected_rule"]["point_of_no_return_day"].as_f64();
    lost || matches!((day, pnr), (Some(d), Some(p)) if d >= p)
}

/// D5: the count of checks running that read [`past_no_return`], after this one.
pub(crate) fn no_return_run(before: i64, j: &Judgement) -> i64 {
    if past_no_return(j) {
        before + 1
    } else {
        0
    }
}

pub(super) fn check(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    roster: &Value,
    wars: &Value,
    now: GameHour,
) {
    let ops = super::list(plan, "operations");
    let running: Vec<(usize, &Value, String, GameHour)> = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| {
            let id = super::op_id(op, i);
            let exec = state.done.get(&super::key(&id, "exec")).copied()?;
            (super::started(state, &id)).then_some((i, op, id, exec))
        })
        .collect();
    let due: Vec<usize> = (0..running.len())
        .filter(|n| !state.skipped(now, "opjudge", &running[*n].2))
        .collect();
    if due.is_empty() {
        return;
    }
    let me = super::player(tools, plan);
    let stats = tools
        .call("hoi4_war_stats", &json!({}))
        .unwrap_or(Value::Null);
    let pairs: Vec<(usize, &Value)> = running.iter().map(|(i, op, _, _)| (*i, *op)).collect();
    for n in due {
        let (i, op, id, exec) = &running[n];
        state.skip(now, "opjudge", id, super::CHECK_HOURS);
        let mut mem = load(state, id);
        // the enemy set is the one fixed at the first check (an enemy handed over later by an
        // operation that ended is not this one's)
        let tags: Vec<String> = if mem.checks > 0 && !mem.weights.is_empty() {
            mem.weights.keys().cloned().collect()
        } else {
            primary_enemies(op, *i, &pairs)
        };
        let primed = state.done.get(&super::key(id, "primed")).copied();
        let (start, from) = match mem.clock {
            Some(c) => (c, "declaration".to_string()),
            None => clock_start(op, &tags, *exec, primed, &|t| war_since(&stats, &me, t)),
        };
        if from != "execution" {
            mem.clock = Some(start);
        }
        let mut spec = spec_of(plan, op, id, start, &tags);
        spec.clock = from;
        spec.enemies = tags.clone();
        spec.moved = state.done.get(&super::key(id, "moved")).copied();
        spec.lines = state.done.get(&super::key(id, "line")).copied();
        let enemies = enemies_of(op, &tags, wars, &stats, &me);
        let armies = armies_of(state, op, roster);
        let j = judge(&spec, &enemies, &armies, now, &mut mem);
        save(state, id, &mem);
        // D5: the checks running past the point of no return (the abort rule reads it)
        let before = state.done.get(&k(id, "pnr")).copied().unwrap_or(0);
        state.done.insert(k(id, "pnr"), no_return_run(before, &j));
        state.op_notes.insert(format!("judge:{id}"), note(id, &j));
        for (kind, urgent, row) in j.rows {
            eprintln!("[judge] {row}");
            crate::watch::feed().note(kind, urgent, row);
        }
    }
    // an operation that ended clears its open raise
    for (i, op) in ops.iter().enumerate() {
        let id = super::op_id(op, i);
        let ended = state.done.contains_key(&super::key(&id, "end"));
        if ended && state.done.contains_key(&k(&id, "raised")) {
            let mem = load(state, &id);
            let spec = Spec {
                id: id.clone(),
                ..Spec::default()
            };
            let ev = json!({"day": null, "reasons": ["the operation ended"]});
            let row = row(
                OPERATION_FAILING,
                "cleared",
                &spec,
                Verdict::OnTrack,
                "info",
                now,
                mem.raised,
                &ev,
            );
            crate::watch::feed().note(OPERATION_FAILING, false, row);
            state.done.remove(&k(&id, "raised"));
        }
    }
}

#[cfg(test)]
#[path = "plan_judge_tests.rs"]
mod tests;
