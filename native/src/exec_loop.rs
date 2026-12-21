//! The executor core loop (CONTRACT.md "executor core interface", draft 0): driven by
//! the hour signal (a picture whose game hour is new), never by a wall timer. Each new hour:
//!
//! 1. one picture (`hoi4_snapshot` with the held counters, or one read a section where the server
//!    has none), plus the extra reads the lanes declare, each made once;
//! 2. the orders still pending are judged from this picture (`Expect`), never re-sent; an order
//!    unseen after [`UNSEEN_PICTURES`] newer pictures is `Diverged("never_seen")`;
//! 3. every due lane decides (pure: no tool call, no sleep, no model wait); requests whose deadline
//!    passed unanswered run their default order;
//! 4. the stop-gap guard answers `intent:guard:<TAG>` while no units lane is registered;
//! 5. one order per object (`resolve_objects`), every invariant (`exec_rules::check_all`, the one
//!    place orders are checked), then ONE batch out (`hoi4_orders`, or one call an order where the
//!    server has none);
//! 6. a decision record for every choice, refusal and hold (`RUN/decisions.jsonl`);
//! 7. the clock: the plan's top speed, written only when the clock is the core's
//!    ([`clock_ours`], [`SpeedPolicy`]); an hour's work that does not fit before the next is shed
//!    by priority ([`shed_plan`]), never paid for with a slower game.
//!
//! Orders return at once; their effect is judged from the next picture.

use crate::error::{Error, Result};
use crate::exec_core::{
    resolve_objects, Assumption, Decision, Lane, Memory, Order, Outcome, Picture, PictureBuilder,
    Result_,
};
use crate::exec_rules::{check_all, rules, Ledger, Rule};
use crate::plan_run::{GameHour, Tools};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

/// Newer pictures an order with an expectation may stay unseen before it is judged diverged: one
/// picture for the game to take the order, one more for the image to carry it.
pub const UNSEEN_PICTURES: u32 = 2;
/// An order whose look the bridge lists as deferred (`deferred_looks`: the input controller is held by an input
/// order's UI run) stays in flight up to this many newer pictures before it is closed as never_seen.
pub const DEFERRED_PICTURES: u32 = 48;

const DAY: GameHour = 24;

/// An order sent and not yet judged.
#[derive(Clone, Debug)]
struct Sent {
    order: Order,
    /// the hour it was sent (in the never_seen outcome's text)
    hour: GameHour,
    pictures: u32,
    /// sent in a batch: its verdict comes in the snapshot's `orders` section
    batched: bool,
}

/// What one hour of the loop did, with its measured parts (FUNDAMENTALS v2: latency by layer).
#[derive(Clone, Debug, Default)]
pub struct HourReport {
    pub hour: GameHour,
    /// game hours since the previous picture (more than 1: hours went by unseen)
    pub advanced: GameHour,
    /// game hours that went by with no core turn (advanced - 1 after the first picture)
    pub hours_missed: GameHour,
    /// of those, the hours missed while orders waited (a missed hour with nothing due costs nothing)
    pub missed_with_work: GameHour,
    /// orders with no in-process route queued for the slow path (the input's owner)
    pub queued: usize,
    /// orders handed to the poster thread this hour, and batch answers taken (with the wall ms
    /// the slowest of them took on the poster, outside the hour)
    pub posted: usize,
    /// poster answers taken (batches, not orders: one answer carries every order of its batch)
    pub answers: usize,
    /// orders posted and not yet answered at the end of the hour
    pub in_flight: usize,
    pub answered_orders: usize,
    pub post_ms_max: f64,
    /// what the game refused at the post this hour (tool, code)
    pub refusals: Vec<Value>,
    pub picture_ms: f64,
    /// wall ms of each lane's decide, the decision records' writing, and the time between rows
    pub lanes_ms: BTreeMap<String, f64>,
    pub records_ms: f64,
    pub between: Value,
    /// where the picture's milliseconds went: the snapshot call, the server's own parts (capture,
    /// per section) and each extra read
    pub picture_parts: Value,
    pub decide_ms: f64,
    pub send_ms: f64,
    pub total_ms: f64,
    pub lanes_run: Vec<&'static str>,
    /// orders the order tool gave a receipt for (a result row in the batch answer, or the tool's
    /// own answer when sent alone): an order without one is not counted as sent
    pub sent: usize,
    /// of those, sent alone because the batch has no in-process route for their kind
    pub alone: usize,
    /// orders that went out and came back with no receipt (each also a fault row)
    pub unreceipted: usize,
    pub refused: usize,
    pub deferred: usize,
    pub judged: usize,
    /// orders whose receipt was already final at the post (the tool read the game back at once):
    /// they get no verdict in a later picture, so `judged` does not count them
    pub settled_at_send: usize,
    pub speed_order: Option<u8>,
    /// the game's speed at this hour, the reason of an order, the game hours at each speed so far
    pub speed: Option<u8>,
    pub speed_reason: Option<String>,
    pub speed_verdict: Option<Value>,
    /// the clock's term this hour: top (the clock is ours: the plan's top speed) or clock_not_ours
    pub speed_term: Option<String>,
    /// why the old tick's work waits (telemetry; it sets no speed)
    pub tick_wait: Option<String>,
    /// the lanes skipped this hour because the hour's work did not fit before the next (load
    /// shedding, lowest urgency first), each with the game hours it has been skipped running
    pub shed: Vec<Value>,
    pub speed_hours: BTreeMap<String, GameHour>,
    pub faults: Vec<String>,
    /// THE OUTBOX at the hour's end: orders decided and not yet handed to the poster (it had a
    /// batch in hand), the oldest one's wait in game hours, the orders a newer decision of the same
    /// kind replaced there, those cut as older than their kind's tolerance, the batch's cap
    pub outbox: usize,
    pub outbox_wait_max: GameHour,
    pub superseded: usize,
    pub stale_cut: usize,
    /// decided orders this hour that left the core with no accounted end (sent and verified,
    /// refused with a reason, replaced, or withdrawn by their lane with a named row)
    pub unaccounted: usize,
    /// waiting orders the hour's picture dropped (gone, satisfied or unknown): [`Core::judge_waiting`]
    pub picture_cut: usize,
    pub post_cap: Option<usize>,
    /// orders waiting for the input route (no in-process route for their kind), counted apart
    pub input_queue: usize,
    /// THE INPUT RUN'S BUDGET this hour ([`input_turn`]): times the input worker gave the game
    /// input back to the picture, and the wall (ms) of input orders that alone ran past the hour
    pub input_yields: usize,
    pub input_over_ms: f64,
    /// the held speed's change this hour and why ([`SpeedPolicy::keep_up`]); the speed held
    pub speed_choice: Option<Value>,
    pub speed_held: Option<u8>,
    /// THE OUTBOX NUMBERS at the hour's end ([`OutboxStats`]): what waits, how long, what got
    /// through per game hour, how old the picture is
    pub outbox_stats: OutboxStats,
    /// since the loop started: orders closed as never_seen with neither a verdict nor a sign, the verdicts that
    /// came after such a close (applied to the lane then), and the pictures an order was kept in flight because
    /// the bridge listed its look as deferred (a held input controller)
    pub unanswered_total: usize,
    pub late_verdicts: usize,
    pub deferred_kept: usize,
}

impl HourReport {
    pub fn json(&self) -> Value {
        let mut v = self.json_core();
        v["outbox_stats"] = self.outbox_stats.json();
        v["unaccounted"] = json!(self.unaccounted);
        v["input_yields"] = json!(self.input_yields);
        v["input_over_ms"] = json!(self.input_over_ms);
        v
    }

    fn json_core(&self) -> Value {
        json!({"hour": self.hour, "advanced": self.advanced, "hours_missed": self.hours_missed, "queued": self.queued,
            "posted": self.posted, "answers": self.answers, "in_flight": self.in_flight, "answered_orders": self.answered_orders, "post_ms_max": self.post_ms_max, "refusals": self.refusals,
            "ms": {"picture": self.picture_ms, "picture_parts": self.picture_parts, "decide": self.decide_ms, "lanes": self.lanes_ms, "records": self.records_ms, "send": self.send_ms, "total": self.total_ms, "between": self.between},
            "unanswered_total": self.unanswered_total, "late_verdicts": self.late_verdicts, "deferred_kept": self.deferred_kept,
            "lanes": self.lanes_run, "sent": self.sent, "alone": self.alone, "unreceipted": self.unreceipted,
            "refused": self.refused, "deferred": self.deferred,
            "judged": self.judged, "settled_at_send": self.settled_at_send, "speed_order": self.speed_order, "missed_with_work": self.missed_with_work, "speed": self.speed, "speed_reason": self.speed_reason, "speed_verdict": self.speed_verdict, "speed_term": self.speed_term, "tick_wait": self.tick_wait, "shed": self.shed, "speed_hours": self.speed_hours, "faults": self.faults,
            "outbox": self.outbox, "outbox_wait_max": self.outbox_wait_max, "superseded": self.superseded, "stale_cut": self.stale_cut,
            "picture_cut": self.picture_cut, "post_cap": self.post_cap, "input_queue": self.input_queue,
            "speed_choice": self.speed_choice, "speed_held": self.speed_held.map(|v| v + 1)})
    }
}

/// An order's urgency class for the outbox numbers and the speed rule ([`crate::plan_run::Backlog`]
/// `pending`): 0 urgent (its kind's post tolerance is shorter than a game day: units that move
/// and fight by the hour), 1 necessary (another military kind: a group's plan, air, fleets), 2 the
/// rest (the economy's, the daily tick's). Derived from the kind's own tolerance, no table.
pub fn urgency_class(o: &Order) -> usize {
    let (kind, tol, _) = order_tolerance(o);
    if tol < DAY {
        0
    } else if crate::ownership::family_of(&o.tool)
        .is_some_and(|f| POST_TOLERANCE.iter().any(|(k, _, _)| *k == f.name))
        || kind.starts_with("army")
    {
        1
    } else {
        2
    }
}

/// AN ORDER'S POST TIER (lower goes first): its [`urgency_class`] raised by its wait over its kind's
/// own tolerance ([`order_tolerance`]): ceil((class + 1) x the share of its tolerance left). A fresh
/// urgent order is tier 1, a fresh necessary one 2, the rest 3; a necessary order joins the urgent
/// ones at half its tolerance, the rest at a third of theirs, and every order reaches tier 0 at its
/// tolerance and goes below 0 past it: no order waits behind a newer class while its own time runs
/// out, and the bound on any order's wait is its own tolerance (no table: classes and tolerances
/// are the kinds' own).
pub fn post_tier(o: &Order, waited: GameHour) -> i64 {
    let tol = order_tolerance(o).1.max(1) as f64;
    let left = 1.0 - waited.max(0) as f64 / tol;
    ((urgency_class(o) + 1) as f64 * left).ceil() as i64
}

/// THE INPUT RUN'S BUDGET (pure; the input worker's turn before each mouse order). A run is the
/// orders the worker takes without giving the game input back; while it runs, the core's picture
/// read waits for the input (a war bed: an army move waited 11.8 s for its picture behind an
/// officer-corps order and a template edit). The budget is one game hour's measured wall at the
/// speed now (`hour_ms`): the run yields once its orders' wall (`run_ms`) and the next order's
/// measured wall (`cost`) would pass it; the rest stays queued for the next run. An order whose
/// own wall passes the hour cannot be split: it starts a run only when no waiting order has a
/// lower post tier (`lower_tier_waiting`), so it waits for nothing urgent, and its own wait raises
/// it ([`post_tier`]). UNKNOWN counts against the order: an unmeasured hour yields after every
/// order, an unmeasured cost runs only at a run's start, as a long order. Ok(true): a long order
/// taken (its cost goes on record); Err: why the run yields.
pub fn input_turn(
    run_ms: f64,
    hour_ms: Option<f64>,
    cost: Option<f64>,
    lower_tier_waiting: bool,
) -> std::result::Result<bool, &'static str> {
    let Some(budget) = hour_ms.filter(|h| *h > 0.0) else {
        return if run_ms > 0.0 {
            Err("hour_ms_unknown")
        } else {
            Ok(false)
        };
    };
    match cost {
        Some(c) if run_ms + c <= budget => Ok(false),
        _ if run_ms > 0.0 => Err("run_over_hour"),
        _ if lower_tier_waiting => Err("long_order_waits_for_a_lower_tier"),
        _ => Ok(true),
    }
}

/// The backlog rule's ceiling in the core (the game's 1-5): under the plan's key the plan's top
/// (`max`, internal 0-4) caps the rule's ceiling; under the session's setting the rule's own
/// ceiling (the owner's range) stands over the plan's fixed speeds and its `max`.
pub fn rule_ceiling(source: crate::plan_run::RuleSource, ceiling: u8, max: u8) -> u8 {
    match source {
        crate::plan_run::RuleSource::Session => ceiling,
        crate::plan_run::RuleSource::Plan => ceiling.min(max + 1),
    }
}

/// THE OUTBOX NUMBERS (read-only; the owner's stream view and the speed rule's measurement):
/// orders waiting (outbox and input queue) by urgency class and by post-tolerance kind, the
/// oldest wait in game hours (necessary classes apart), orders in the poster's hand, orders
/// decided, sent and verified per game hour over the last row, and how old the picture the
/// decisions are made on is (the game hours a row covers, smoothed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutboxStats {
    pub pending_by_class: [usize; 3],
    pub pending_by_kind: BTreeMap<&'static str, usize>,
    pub oldest_pending_h: GameHour,
    pub oldest_necessary_h: GameHour,
    /// the smallest post tolerance among the necessary orders waiting (None: none waits)
    pub necessary_tolerance_h: Option<GameHour>,
    pub in_flight: usize,
    pub oldest_in_flight_h: GameHour,
    /// WHAT the oldest is (the order's tool), apart for the orders still WAITING to be sent (all
    /// classes; the necessary ones) and the orders SENT and awaiting the game's answer: a posted
    /// order awaiting its picture is not a backlog of work not sent (a peace bed: the speed rule
    /// read one sent order's 12 h as a necessary wait and left speed 5 for two months)
    pub oldest_pending_kind: Option<String>,
    pub oldest_necessary_kind: Option<String>,
    pub oldest_in_flight_kind: Option<String>,
    /// THE PLAN'S DATED ROWS PAST THEIR PLANNED DAY AND NOT DONE, as the planner names them in
    /// its `[dated]` rows (lane, row, planned, days_past_planned, outcome, why; the newest per
    /// row): a slipping preparation or declaration is necessary work not getting through
    pub dated_late: Vec<Value>,
    /// the countries we are at war with (None: the wars section was not read: UNKNOWN), so a
    /// declaration whose war already runs is not read as slipped
    pub at_war_with: Option<Vec<String>>,
    /// THE INPUT BUDGET over the last finished row (the row's own at the hour's end): how often a
    /// mouse run gave way at the hour's measured wall, and the wall milliseconds runs spent past it
    pub input_yields: usize,
    pub input_over_ms: f64,
    /// per game hour of the last row (None: no row measured yet)
    pub decided_per_h: Option<f64>,
    pub sent_per_h: Option<f64>,
    pub verified_per_h: Option<f64>,
    pub picture_age_h: f64,
}

impl OutboxStats {
    pub fn json(&self) -> Value {
        json!({"pending": {"urgent": self.pending_by_class[0], "necessary": self.pending_by_class[1], "other": self.pending_by_class[2]},
            "pending_by_kind": self.pending_by_kind, "oldest_pending_h": self.oldest_pending_h,
            "oldest_necessary_h": self.oldest_necessary_h, "necessary_tolerance_h": self.necessary_tolerance_h,
            "in_flight": self.in_flight, "oldest_in_flight_h": self.oldest_in_flight_h,
            "oldest_pending_kind": self.oldest_pending_kind, "oldest_necessary_kind": self.oldest_necessary_kind,
            "oldest_in_flight_kind": self.oldest_in_flight_kind, "dated_late": self.dated_late,
            "at_war_with": self.at_war_with, "input_yields": self.input_yields, "input_over_ms": self.input_over_ms,
            "decided_per_h": self.decided_per_h, "sent_per_h": self.sent_per_h, "verified_per_h": self.verified_per_h,
            "picture_age_h": self.picture_age_h})
    }
}

/// The orders counted since the last row ended: decided (handed to the core by a lane), sent
/// (handed to the poster or posted), verified (the game's Applied).
#[derive(Clone, Copy, Debug, Default)]
struct RowCounts {
    decided: usize,
    sent: usize,
    verified: usize,
}

/// THE SPEED WRITER (the owner: "as fast as possible always"; and the clock is the agent's only
/// when it owns it: see [`clock_ours`]). When the core owns the clock it asks for the plan's top
/// speed (`max`), held lower only while the core does not keep up ([`SpeedPolicy::keep_up`]: the
/// owner's "fastest speed it keeps up with"); work that does not fit is also shed by priority
/// ([`shed_plan`]). A paused game gets no speed write (a pause is [`PauseWatch`]'s).
///
/// Measured, for the shedding budget and the rows: the wall milliseconds a game hour lasts at each
/// speed seen (a speed never measured is assumed to halve the hour of the one below it, replaced
/// by the measurement as soon as it runs there).
#[derive(Clone, Debug)]
pub struct SpeedPolicy {
    pub max: u8,
    hour_ms: BTreeMap<u8, f64>,
    /// the last running picture: its hour, wall time and the speed it showed
    last_seen: Option<(GameHour, Instant, u8)>,
    /// the speed the writer last asked for and why (for the decision record)
    pub last_reason: String,
    /// the measured wall ms of one core cycle (its own work per game hour), smoothed
    pub cycle_ms: f64,
    asked: Option<(u8, GameHour)>,
    /// game hours spent at each speed ("paused", or "speed N" on the game's own 1..5 scale)
    pub hours_at: BTreeMap<String, GameHour>,
    /// the clock as the last read showed it: the hours up to the next read went at it
    counted: Option<(Option<u8>, bool)>,
    /// THE SPEED HELD (internal 0..4, never above `max`): the fastest the core keeps up with
    /// ([`Self::keep_up`]); None until the first judgement (then `max`)
    pub held: Option<u8>,
    /// the last [`KEEP_UP_WINDOW`] rows' signs since the last change (hours over, orders waiting
    /// over their tolerance, orders cut stale), game hours of slack since, and the hour of the
    /// last change
    window: VecDeque<RowSigns>,
    slack_since: Option<GameHour>,
    changed_at: Option<GameHour>,
}

/// One row's signs of falling behind ([`SpeedPolicy::keep_up`]).
#[derive(Clone, Copy, Debug, Default)]
struct RowSigns {
    hours: bool,
    queue: bool,
    stale: bool,
}

/// What the core measured this hour for [`SpeedPolicy::keep_up`].
#[derive(Clone, Debug, Default)]
pub struct KeepUp {
    /// the core's own work per row (ms, smoothed), the game hours this row covered (1: it saw
    /// every hour) and the same smoothed (for the row's text)
    pub cycle_ms: f64,
    pub advanced: GameHour,
    pub hours_a_row: f64,
    /// the game hours a row may cover and still serve the work decided lately: half the smallest
    /// post tolerance of the kinds decided within a game day (army orders: 3; only the economy's:
    /// 12), never under [`KEEP_UP_HOURS`] (0: that floor)
    pub hours_allowed: f64,
    /// the oldest decision waiting in the outbox, in game hours, and the smallest tolerance of
    /// the kinds waiting; orders cut stale this hour
    pub queue_age: GameHour,
    pub queue_tolerance: GameHour,
    pub stale_cut: usize,
    /// game hours the post in hand has run (0: none in hand)
    pub post_age: GameHour,
}

/// The game hours a row may cover for the work decided lately (`kinds`: order kind -> the last
/// hour one was decided): half the smallest post tolerance among the kinds decided within a game
/// day, never under [`KEEP_UP_HOURS`]; nothing decided lately: the floor.
pub fn hours_allowed(kinds: &BTreeMap<&'static str, GameHour>, now: GameHour) -> f64 {
    let tol = |kind: &str| {
        POST_TOLERANCE
            .iter()
            .find(|(k, _, _)| *k == kind)
            .map_or(POST_TOLERANCE_OTHER.0, |(_, t, _)| *t)
    };
    kinds
        .iter()
        .filter(|(_, at)| now - **at < DAY)
        .map(|(k, _)| tol(k))
        .min()
        .map_or(KEEP_UP_HOURS, |t| (t as f64 / 2.0).max(KEEP_UP_HOURS))
}

/// A row sees this many game hours at most and still serves its orders within the hour they are
/// decided or the next (the floor of [`hours_allowed`]).
pub const KEEP_UP_HOURS: f64 = 2.0;
/// THE ROWS JUDGED TOGETHER: a step down needs more than half of the last this many rows behind
/// on one sign (stale cuts: in two of them), all measured at the speed held. One slow row is no
/// trend: a live France bed (q81) stepped from 5 down to 1 on single slow pictures (2 s once),
/// each counted three times by a smoothed average, and on one long post; the game then ran at
/// speeds 1-3 with the core idle most of each hour (7.9 s a game day against 2.5 at 5).
pub const KEEP_UP_WINDOW: usize = 6;
/// Game hours of slack before a step up (and its margin on the next speed's predicted hours a
/// row); game hours after a change before the next.
pub const SLACK_HOURS: GameHour = 12;
pub const UP_MARGIN: f64 = 1.25;
pub const CHANGE_DWELL_HOURS: GameHour = 6;

impl Default for SpeedPolicy {
    fn default() -> Self {
        Self {
            // the read's and hoi4_time's speed is the INTERNAL index 0..4 (the game's speeds 1 to
            // 5); 4 is the game's top speed. 0 is the slowest speed, never a pause: the pause is
            // the read's own `paused` flag (a live 1939 war bed: 0 read as paused, the bed crawled at speed 1)
            max: 4,
            hour_ms: BTreeMap::new(),
            last_seen: None,
            last_reason: String::new(),
            cycle_ms: 0.0,
            asked: None,
            hours_at: BTreeMap::new(),
            counted: None,
            held: None,
            window: VecDeque::new(),
            slack_since: None,
            changed_at: None,
        }
    }
}

/// Why the old tick's work waits, from its waiting fact (`tick:waiting`, written when a tick run
/// ends): its steps with an order due (`order_due`), or the lanes a game day without a turn (the
/// fact's `lanes_without_turn` when it carries them; else a fact a game day old while NO tick run
/// is in progress: no lane had a turn). A run in progress (`running`: started, not ended; a live
/// war bed's runs lasted 24-56 game hours) is work going on, never starvation. Telemetry only: it
/// sets no speed. No fact: the tick is not hosted, nothing waits.
pub fn tick_wait(fact: Option<&Value>, hour: GameHour, running: bool) -> Option<String> {
    let f = fact?;
    let at = f["hour"].as_i64()?;
    let steps = f["steps"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let starved: Vec<&str> = f["lanes_without_turn"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if f["waiting"] == json!(true) && f["order_due"] == json!(true) {
        return Some(format!(
            "tick steps with an order due: {}",
            if steps.is_empty() { "unnamed" } else { &steps }
        ));
    }
    if !starved.is_empty() {
        return Some(format!(
            "{} tick lanes a game day without a turn: {}",
            starved.len(),
            starved
                .iter()
                .take(6)
                .copied()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    (!running && hour - at >= DAY).then(|| {
        format!(
            "no tick run ended for {} game hours and none is in progress: no tick lane had a turn",
            hour - at
        )
    })
}

/// WHETHER THE CORE OWNS THE GAME CLOCK (the owner: multiplayer compatibility is fundamental; the
/// agent operates while the game advances independently). Only when the plan's `speed.owner` is
/// "agent" (the default; the same key the plan's own speed rule reads) AND the session is single
/// player: a host's or a client's clock, or a session not yet known, is someone else's. Err: why
/// not, for the telemetry row that takes the place of every clock write.
pub fn clock_ours(plan: &Value, session: &str) -> std::result::Result<(), String> {
    if plan["speed"]["owner"] == json!("none") {
        return Err("the plan's speed.owner is none".into());
    }
    if session != "single_player" {
        let s = if session.is_empty() {
            "unknown"
        } else {
            session
        };
        return Err(format!(
            "the session is {s}, not single player: the clock runs as its owner sets it"
        ));
    }
    Ok(())
}

impl SpeedPolicy {
    /// Wall seconds an unexplained pause stands in an unattended run before the core undoes it
    /// (the default of the plan's `speed.pause_grace_s`).
    pub const PAUSE_GRACE_S: u64 = 45;
    /// The same speed is asked again only after this many game hours without it (no order churn
    /// while a write is on its way).
    pub const ASK_AGAIN_HOURS: GameHour = 6;

    /// Feeds one picture: its hour, the game speed and pause. `now` is the wall clock of the
    /// picture.
    pub fn observe(&mut self, hour: GameHour, speed: Option<u8>, paused: bool, now: Instant) {
        // an hour's length is measured only from an interval that ran wholly at one speed: both
        // pictures show it (a live war bed booked intervals that changed speed inside them to the
        // new speed: the second speed's entry was polluted)
        if let (Some((h0, t0, s0)), Some(s), false) = (self.last_seen, speed, paused) {
            if hour > h0 && s0 == s {
                let per = now.duration_since(t0).as_secs_f64() * 1000.0 / (hour - h0) as f64;
                let e = self.hour_ms.entry(s).or_insert(per);
                *e = 0.8 * *e + 0.2 * per;
            }
        }
        match (paused, speed) {
            (false, Some(s)) => self.last_seen = Some((hour, now, s)),
            _ => self.last_seen = None,
        }
    }

    /// One game hour's core work (ms), smoothed.
    pub fn cycle(&mut self, c: f64) {
        self.cycle_ms = if self.cycle_ms > 0.0 {
            0.7 * self.cycle_ms + 0.3 * c
        } else {
            c
        };
    }

    /// The wall milliseconds of one game hour at `speed`: measured, or half the measured speed
    /// below it.
    pub fn hour_ms_at(&self, speed: u8) -> Option<f64> {
        if let Some(v) = self.hour_ms.get(&speed) {
            return Some(*v);
        }
        if let Some((s, v)) = self.hour_ms.range(..speed).next_back() {
            return Some(v / f64::from(1u32 << (speed - s).min(8)));
        }
        // below the slowest speed measured: twice its hour a step down (until measured)
        let (s, v) = self.hour_ms.range(speed..).next()?;
        Some(v * f64::from(1u32 << (s - speed).min(8)))
    }

    /// THE SPEED BY WHAT THE CORE KEEPS UP WITH (the owner's decision: the fastest speed at which
    /// the core still sees the hours that matter and serves its orders; never a pause). Behind: a
    /// row covers more than [`KEEP_UP_HOURS`] game hours at the speed held, or an order waited its
    /// kind's tolerance or was cut stale, or the post in hand has run longer than its
    /// tolerance allows. A sign on more than half of the last [`KEEP_UP_WINDOW`] rows measured at
    /// the speed held (stale cuts: two of them) steps the held speed down one; [`SLACK_HOURS`]
    /// of slack where the next speed's predicted hours a row fit with [`UP_MARGIN`] step it up one;
    /// no change within [`CHANGE_DWELL_HOURS`] of the last. Returns the `speed_choice` row of a
    /// change (why, with the numbers).
    pub fn keep_up(
        &mut self,
        hour: GameHour,
        speed: Option<u8>,
        paused: bool,
        k: &KeepUp,
    ) -> Option<Value> {
        let held = *self.held.get_or_insert(self.max);
        if held > self.max {
            self.held = Some(self.max);
            return Some(
                json!({"from": held + 1, "to": self.max + 1, "why": "the plan's ceiling is lower"}),
            );
        }
        let (Some(_), false) = (speed, paused) else {
            return None;
        };
        let hour_ms = self.hour_ms_at(held).unwrap_or(0.0);
        let per_row = k.hours_a_row;
        let tol = k.queue_tolerance.max(1);
        let allowed = k.hours_allowed.max(KEEP_UP_HOURS);
        let changed_at = self.changed_at;
        let since_change = |age: GameHour| changed_at.is_none_or(|c| hour - age >= c);
        self.window.push_back(RowSigns {
            hours: k.advanced as f64 > allowed,
            // an order at the edge of its kind's tolerance (the next cut drops it), not half of it:
            // on the France bed a post in hand held the outbox 4-6 hours of a 6 for four rows and the
            // half-tolerance sign took the speed a second step down while nothing was cut
            // only waits and cuts of orders decided since the last change count: a wait that began
            // at the old speed says nothing of the new one (the France bed: one post in hand took
            // two steps down, the second on the same orders)
            queue: (k.queue_age > tol && since_change(k.queue_age))
                || (k.post_age > tol && since_change(k.post_age)),
            stale: k.stale_cut > 0 && since_change(tol),
        });
        while self.window.len() > KEEP_UP_WINDOW {
            self.window.pop_front();
        }
        let n = self.window.len();
        let count = |f: fn(&RowSigns) -> bool| self.window.iter().filter(|r| f(r)).count();
        let (hours, queue, stale) = (count(|r| r.hours), count(|r| r.queue), count(|r| r.stale));
        let mut why: Vec<String> = Vec::new();
        if hours * 2 > n {
            why.push(format!("{hours} of the last {n} rows covered over {allowed} game hours ({per_row:.1} smoothed) at speed {} ({hour_ms:.0} ms an hour), a row takes {:.0} ms", held + 1, k.cycle_ms));
        }
        if queue * 2 > n {
            why.push(format!("{queue} of the last {n} rows had an order waiting past its kind's {tol} game hours or a post in hand past it (now {} and {})", k.queue_age, k.post_age));
        }
        if stale >= 2 {
            why.push(format!("orders cut stale in {stale} of the last {n} rows"));
        }
        let settled = self
            .changed_at
            .is_none_or(|c| hour - c >= CHANGE_DWELL_HOURS);
        if !why.is_empty() {
            self.slack_since = None;
            if n >= KEEP_UP_WINDOW && settled && held > 0 {
                self.window.clear();
                self.held = Some(held - 1);
                self.changed_at = Some(hour);
                return Some(
                    json!({"from": held + 1, "to": held, "why": format!("behind: {}", why.join("; ")),
                    "cycle_ms": k.cycle_ms, "hour_ms": hour_ms, "hours_a_row": per_row}),
                );
            }
            return None;
        }
        let since = *self.slack_since.get_or_insert(hour);
        if held < self.max && settled && hour - since >= SLACK_HOURS {
            let next = self.hour_ms_at(held + 1)?;
            let predicted = k.cycle_ms / next;
            if predicted * UP_MARGIN <= k.hours_allowed.max(KEEP_UP_HOURS) {
                self.held = Some(held + 1);
                self.changed_at = Some(hour);
                self.slack_since = None;
                self.window.clear();
                return Some(json!({"from": held + 1, "to": held + 2, "why": format!(
                    "{} game hours with slack: a row takes {:.0} ms, {predicted:.1} game hours at speed {} ({next:.0} ms an hour)", hour - since, k.cycle_ms, held + 2),
                    "cycle_ms": k.cycle_ms, "hour_ms": next, "hours_a_row": predicted}));
            }
        }
        None
    }

    /// The writer's intent this hour: the plan's top speed when the game runs below it (asked
    /// again only after [`Self::ASK_AGAIN_HOURS`]); None at the top, paused, or unread. The caller
    /// writes it only when the clock is ours ([`clock_ours`]); otherwise it becomes a row.
    pub fn want(&mut self, hour: GameHour, speed: Option<u8>, paused: bool) -> Option<Value> {
        let s = speed?;
        let top = self.held.unwrap_or(self.max).min(self.max);
        if paused
            || s == top
            || self
                .asked
                .is_some_and(|(v, h)| v == top && hour - h < Self::ASK_AGAIN_HOURS)
        {
            return None;
        }
        self.asked = Some((top, hour));
        self.last_reason = if top == self.max {
            format!(
                "as fast as possible: the plan's top speed {} (the game ran at {})",
                u32::from(top) + 1,
                u32::from(s) + 1
            )
        } else {
            format!("the fastest speed the core keeps up with: {} (the game ran at {}; the plan's top {})", u32::from(top) + 1, u32::from(s) + 1, u32::from(self.max) + 1)
        };
        Some(json!({"speed": top}))
    }

    /// The last ask was not taken: the next hour may ask again.
    pub fn forget_ask(&mut self) {
        self.asked = None;
    }

    /// Game hours at each speed, for the row totals: the hours since the last read went at the
    /// clock THAT read showed (a paused game passes no hours; a live war bed counted 88 hours
    /// that ran at the top as "paused" because the harness had paused the game before the read
    /// after them). The totals are the run's running sums: a row's figures are never summed
    /// with the rows before it.
    pub fn count(&mut self, speed: Option<u8>, paused: bool, hours: GameHour) {
        // (hours that passed after a paused read went at the clock read now: someone resumed it)
        let (speed, paused) = match self.counted.replace((speed, paused)) {
            Some((s0, false)) => (s0, false),
            _ => (speed, paused),
        };
        let k = match (paused, speed) {
            (true, _) => "paused".to_string(),
            (false, Some(v)) => format!("speed {}", u32::from(v) + 1),
            (false, None) => "unread".to_string(),
        };
        *self.hours_at.entry(k).or_insert(0) += hours.max(0);
    }
}

/// The exact arguments of the core's clock write: the target, a request id unique to the run and
/// hour, and the run's lease token (the tool refuses a write without one).
/// Orders of this process that left the game paused: the tool layer notes every order (a call
/// with a request id) whose pause read went from running before it to paused after it; the core
/// takes the notes at its next look at the clock.
static LEFT_PAUSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Noted where every tool call ends (the `[action]` row): `order` when the call carried a request
/// id; a read that saw the game paused under it is no cause (someone paused during the read).
pub fn note_action_pause(tool: &str, order: bool, before: Option<bool>, after: Option<bool>) {
    if let Some(t) = left_paused(tool, order, before, after) {
        if let Ok(mut v) = LEFT_PAUSED.lock() {
            v.push(t);
        }
    }
}

/// The order that left the game paused, from one action's pause read.
pub fn left_paused(
    tool: &str,
    order: bool,
    before: Option<bool>,
    after: Option<bool>,
) -> Option<String> {
    (order && before == Some(false) && after == Some(true)).then(|| tool.to_string())
}

fn take_left_paused() -> Vec<String> {
    LEFT_PAUSED
        .lock()
        .map(|mut v| std::mem::take(&mut *v))
        .unwrap_or_default()
}

/// What the core does about the pause at one look at the clock.
#[derive(Clone, Debug, PartialEq)]
pub enum PauseAct {
    Nothing,
    /// our own order paused the game: unpause now (the try's number)
    Unpause(u32),
}

/// THE PAUSE IS TOLD APART BY WHAT BEGAN IT (the owner: the agent never pauses the game, and
/// never fights a human's pause; a live game stood paused 50 minutes after a save order left it
/// paused: the core looked only at new game hours, and a paused game has none). A pause that
/// begins with an order of ours (an order of ours that read the clock running before it and paused
/// after it, or, with the clock running at the look before, one of ours in flight across it) is ours: undone at once, again at every
/// look until the clock runs, a fault row when it happens (the tool is to be fixed) and a louder
/// one when the unpause has not taken after `LOUD` looks; a pause with no order of ours around it
/// is someone else's: one row, left alone.
#[derive(Clone, Debug, Default)]
pub struct PauseWatch {
    /// the clock at the last look: running (true) or paused (false)
    running: Option<bool>,
    /// our pause standing: (the orders that began it, unpause tries)
    ours: Option<(String, u32)>,
    theirs: bool,
    /// an unexplained pause: since when, and the last unattended unpause asked
    theirs_since: Option<Instant>,
    theirs_tried: Option<Instant>,
    /// a pause asked by a clock write (its request id): the asker's, never undone by the core
    asked: Option<String>,
}

impl PauseWatch {
    /// The clock ran at the last look (or none was taken yet).
    pub fn running_now(&self) -> bool {
        self.running != Some(false)
    }

    /// A deliberate pause asked by a clock write (`hoi4_time` paused:true, its request id), taken from
    /// the tool layer at a look that read the game paused: no order in flight is blamed for it and it
    /// is never undone.
    pub fn asked(&mut self, request_id: Option<String>) {
        if request_id.is_some() {
            self.asked = request_id;
        }
    }

    /// Unpause tries after which a pause of ours still standing is the louder fault.
    pub const LOUD: u32 = 3;

    /// One look at the clock: `paused` as read, `orders` of ours around the change (noted as
    /// leaving it paused, or in flight). Rows for the record, faults for the hour's report.
    /// `window`: an event or menu the picture shows open (the game's own pause: answered by the
    /// events lane, unpaused by the core). `grace`: in an unattended run (the plan's
    /// `speed.alone`), the wall seconds after which an unexplained pause is undone; None in an
    /// attended run (a human's pause is never fought). `not_ours`: why the clock is not the
    /// core's ([`clock_ours`]): then no pause is ever undone; a pause that begins is one row
    /// (what the core would have asked, and why it does not), its cause still a fault when it was
    /// an order of ours.
    #[allow(clippy::too_many_arguments)]
    pub fn look(
        &mut self,
        hour: GameHour,
        paused: bool,
        orders: &[String],
        window: Option<&str>,
        grace: Option<u64>,
        not_ours: Option<&str>,
        now: Instant,
        rows: &mut Vec<Value>,
        faults: &mut Vec<String>,
    ) -> PauseAct {
        let was = self.running.replace(!paused);
        if let (Some(why), true) = (not_ours, paused) {
            self.ours = None;
            if was != Some(false) {
                let cause = if !orders.is_empty() {
                    Some(orders.join(","))
                } else {
                    window.map(|w| format!("window:{w}"))
                };
                if !orders.is_empty() {
                    faults.push(format!("pause_by_our_order:{}", orders.join(",")));
                }
                self.theirs = true;
                rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "clock_not_ours", "cause": cause,
                    "would_ask": cause.as_ref().map(|_| json!({"paused": false})),
                    "why": format!("the game paused; {why}: no unpause is written, the core keeps judging")}));
            }
            return PauseAct::Nothing;
        }
        if !paused {
            self.asked = None;
            if let Some((cause, tries)) = self.ours.take() {
                rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "pause_undone", "cause": cause, "tries": tries,
                    "why": "our own order left the game paused: unpaused; the clock runs again"}));
            }
            self.theirs_since = None;
            self.theirs_tried = None;
            if std::mem::take(&mut self.theirs) {
                rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "pause_ended_by_someone_else",
                    "why": "the pause someone else made ended: the clock runs"}));
            }
            return PauseAct::Nothing;
        }
        if let (Some(id), false) = (self.asked.as_ref(), self.theirs) {
            self.theirs = true;
            self.ours = None;
            rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "paused_on_request", "request_id": id,
                "why": "a clock write asked this pause (hoi4_time paused:true): the asker's; no order is blamed and the core never undoes it"}));
            return PauseAct::Nothing;
        }
        if self.theirs && self.asked.is_some() {
            return PauseAct::Nothing;
        }
        if let Some((cause, tries)) = self.ours.as_mut() {
            *tries += 1;
            if *tries == Self::LOUD + 1 {
                faults.push(format!("pause_not_undone:{cause}:{}", *tries - 1));
                rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "pause_not_undone", "cause": cause, "tries": *tries - 1,
                    "why": "our own order's pause stands after the unpause was asked at every look: asked again"}));
            }
            return PauseAct::Unpause(*tries);
        }
        // an order of ours read running before it and paused after it is the cause, whatever
        // pause stood before (a live game: a host paused, then saved; the save read the clock
        // running and left it paused, and the host left the unpause to the core)
        if !orders.is_empty() {
            self.theirs = false;
            let cause = orders.join(",");
            faults.push(format!("pause_by_our_order:{cause}"));
            rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "pause_ours", "cause": cause,
                "why": "the clock ran at the last look and an order of ours left it paused: unpaused at once (the order's tool is to be fixed)"}));
            self.ours = Some((cause, 1));
            return PauseAct::Unpause(1);
        }
        // the game's own pause: a window open at it (an event, a menu): the events lane answers
        // it, the core unpauses
        // (an attended run leaves it to the human: the gate of every unexplained pause)
        if let (Some(win), Some(_)) = (window, grace) {
            self.theirs = false;
            rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "pause_by_open_window", "window": win,
                "why": "the game paused with a window open: the events lane answers it and the core unpauses"}));
            self.ours = Some((format!("window:{win}"), 1));
            return PauseAct::Unpause(1);
        }
        if self.theirs {
            let since = *self.theirs_since.get_or_insert(now);
            if let Some(g) = grace {
                let stood = now.duration_since(since).as_secs();
                if stood >= g
                    && self
                        .theirs_tried
                        .is_none_or(|t| now.duration_since(t).as_secs() >= g)
                {
                    self.theirs_tried = Some(now);
                    faults.push(format!("pause_unexplained_undone:{stood}s"));
                    rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "pause_unexplained_undone", "stood_s": stood,
                        "why": "an unattended run: a pause no order of ours and no open window explains is undone after the grace"}));
                    return PauseAct::Unpause(1);
                }
            }
            return PauseAct::Nothing;
        }
        self.theirs = true;
        self.theirs_since = Some(now);
        rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "paused_by_someone_else",
            "why": if grace.is_some() { "the game was paused with no order of ours around it: an unattended run undoes it after the grace" }
                else { "the game was paused with no order of ours around it: left alone (an attended run); the core keeps judging" }}));
        PauseAct::Nothing
    }
}

/// Lanes never shed, with why: their orders lose ground by the hour.
pub const NEVER_SHED: &[(&str, &str)] = &[
    (
        "units",
        "unit orders lose ground by the game hour: a division without its current order",
    ),
    (
        "events",
        "an open event holds its answer and, with the game's pause on events, the clock",
    ),
];

/// One due lane's load for the hour's shedding.
#[derive(Clone, Debug)]
pub struct LaneLoad {
    pub name: &'static str,
    /// its registration place (a lower place is more urgent: the owners' order is their declared
    /// urgency, see exec_owner_lanes::lanes)
    pub index: usize,
    /// its decide's measured wall ms (0 until measured: it runs)
    pub cost_ms: f64,
    /// game hours it has been skipped running: it rises one place an hour
    pub skipped: GameHour,
    /// due at most once a game day (measured): shed last, a skip costs it a whole day
    pub daily: bool,
}

/// THE HOUR'S LOAD SHEDDING. `spent_ms` of the hour is gone (the picture); `budget_ms` is the wall
/// of a game hour at the speed the game runs (None: paused or unmeasured, everything runs). The
/// never-shed lanes run first; the rest by urgency (daily lanes first, then by place less hours
/// skipped) while their measured cost fits the budget; from the first that does not, every lane
/// of lower urgency is skipped. Shedding is only for the lanes' own work: when the picture and the
/// never-shed lanes alone overrun the hour, skipping lanes would not make it fit, and all run.
/// The most urgent sheddable lane always runs, so with the rise of a skipped lane every lane gets
/// a turn within as many hours as there are lanes. Returns (indices into `loads` to run, in that
/// order; indices shed). Pure.
pub fn shed_plan(
    loads: &[LaneLoad],
    spent_ms: f64,
    budget_ms: Option<f64>,
) -> (Vec<usize>, Vec<usize>) {
    let never = |n: &str| NEVER_SHED.iter().any(|(x, _)| *x == n);
    let mut order: Vec<usize> = (0..loads.len()).collect();
    order.sort_by_key(|&k| {
        let l = &loads[k];
        (
            !never(l.name),
            !l.daily,
            l.index as GameHour - l.skipped,
            l.index,
        )
    });
    let (mut run, mut shed) = (Vec::new(), Vec::new());
    let fixed = spent_ms
        + loads
            .iter()
            .filter(|l| never(l.name))
            .map(|l| l.cost_ms)
            .sum::<f64>();
    let budget_ms = budget_ms.filter(|b| fixed <= *b);
    let mut total = spent_ms;
    for k in order {
        let l = &loads[k];
        let fits = budget_ms.is_none_or(|b| total + l.cost_ms <= b);
        let first = run.iter().all(|r: &usize| never(loads[*r].name));
        if never(l.name) || first || (shed.is_empty() && fits) {
            total += l.cost_ms;
            run.push(k);
        } else {
            shed.push(k);
        }
    }
    (run, shed)
}

pub fn speed_args(target: &Value, run: &str, hour: GameHour, lease: &str) -> Value {
    let mut args = target.clone();
    args["request_id"] = json!(format!("{run}:speed:{hour}"));
    args["lease_token"] = json!(lease);
    args
}

/// The clock write, through the controller's queue (crate::controller_queue): while another
/// input action holds the shared controller it waits there at the economy's priority until the
/// priority's deadline, served when the holder lets go; input_busy only at the deadline (the
/// hour after asks again). The daily stop's own pause is answered at once by the queue.
pub fn write_clock(tools: &dyn Tools, args: &Value) -> Result<Value> {
    queued(
        tools,
        "hoi4_time",
        args,
        crate::controller_queue::Priority::Economy,
    )
}

/// An order's call through the controller's queue: while another input action holds the shared
/// controller it waits there by its priority (unit orders and event answers first: `input_rank`
/// 0) until the priority's deadline, served when the holder lets go, then answers as the tool
/// did. (Live: the old loop of eight 250 ms retries on input_busy served 3 orders and failed
/// 4,197 times, taking the game from 1.6 to 7.5 s a game day; the queue serves the order the
/// moment the holder lets go, and the tool runs on this thread, where the queue reads the
/// order's priority and deadline.)
pub fn call_waiting_route(tools: &dyn Tools, tool: &str, args: &Value, rank: u8) -> Result<Value> {
    let p = if rank == 0 {
        crate::controller_queue::Priority::Urgent
    } else {
        crate::controller_queue::Priority::Economy
    };
    queued(tools, tool, args, p)
}

fn queued(
    tools: &dyn Tools,
    tool: &str,
    args: &Value,
    p: crate::controller_queue::Priority,
) -> Result<Value> {
    crate::controller_queue::with_order(p, Some(Instant::now() + p.default_wait()), || {
        tools.call(tool, args)
    })
}

/// The order of the shared input within an hour: 0 for unit orders (the units lane) and event
/// answers, 1 for everything else.
pub fn input_rank(o: &Order) -> u8 {
    u8::from(!(o.lane == crate::exec_units::control::LANE || o.tool.contains("event")))
}

/// Whether the clock tool's answer reads the target back: its receipt (both receipts for a
/// speed-and-pause write) Verified, or a plain read showing the target.
pub fn clock_read_back(a: &Value, want: Option<u8>) -> bool {
    let verified = |r: &Value| r["status"] == "Verified";
    if a.get("receipt").is_some() {
        let receipts = verified(&a["receipt"]) && a.get("speed_receipt").is_none_or(verified);
        // the clock as the tool read it back after the write (the module route): it must show
        // the target, and a running game for a speed write
        return receipts
            && match a
                .get("clock")
                .filter(|c| !c["speed"].is_null() || !c["paused"].is_null())
            {
                Some(c) => {
                    want.is_none_or(|w| c["speed"].as_u64() == Some(u64::from(w)))
                        && (want.is_none() || c["paused"] != json!(true))
                }
                None => true,
            };
    }
    match want {
        Some(w) => a["speed"].as_u64() == Some(u64::from(w)),
        None => a["paused"] == json!(false),
    }
}

/// The clock as a write's answer read it back: the tool's `clock` (speed, paused), else the
/// receipt's detail.
pub fn clock_of_answer(a: &Value) -> Value {
    match a
        .get("clock")
        .filter(|c| !c["speed"].is_null() || !c["paused"].is_null())
    {
        Some(c) => c.clone(),
        None => a["receipt"]["detail"].clone(),
    }
}

/// Method -> the capabilities it needs (methods declare their support). A method
/// is offered only when every capability it needs is proven in a battery bed; with no table read
/// every method is offered and the record says so.
pub const METHODS: &[(&str, &[&str])] = &[
    (
        "pockets",
        &[
            "army_front",
            "army_offensive",
            "army_plan_execute",
            "encirclement_candidates",
        ],
    ),
    (
        "sea_landing",
        &["naval_invasion", "fleet_mission", "port_control"],
    ),
    (
        "paradrop",
        &["paradrop", "air_superiority", "transport_planes"],
    ),
    ("rail", &["railway_build", "supply_read"]),
    (
        "structure",
        &[
            "army_create",
            "army_assign",
            "army_merge",
            "field_marshal_assign",
        ],
    ),
    ("border_guard", &["army_front", "front_plan"]),
    (
        "declaration",
        &["war_goal_justify", "declare_war", "war_risk"],
    ),
    ("volunteers", &["send_volunteers"]),
    ("lend_lease", &["lend_lease"]),
    ("trade", &["trade_buy", "trade_cancel"]),
    ("designs", &["design_create", "design_options"]),
];

/// The capabilities proven in battery beds (`{"proven": [...]}`), read once per run.
#[derive(Clone, Debug, Default)]
pub struct Support {
    proven: Option<BTreeSet<String>>,
}

impl Support {
    pub fn from_value(v: &Value) -> Self {
        Self {
            proven: v["proven"].as_array().map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            }),
        }
    }
    /// Ok when the method may be used; Err names what is unproven. A method missing from the
    /// table is not offered (nothing undeclared runs in a campaign).
    pub fn offered(&self, method: &str) -> std::result::Result<(), String> {
        let Some(need) = METHODS.iter().find(|m| m.0 == method).map(|m| m.1) else {
            return Err(format!("method {method} declares no support"));
        };
        let Some(proven) = &self.proven else {
            return Ok(());
        };
        let missing: Vec<&str> = need
            .iter()
            .copied()
            .filter(|c| !proven.contains(*c))
            .collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!("unproven: {}", missing.join(", ")))
        }
    }
    pub fn table(&self) -> Value {
        json!(METHODS
            .iter()
            .map(|(m, need)| json!({"method": m, "needs": need,
                "offered": self.offered(m).is_ok(),
                "why": self.offered(m).err()}))
            .collect::<Vec<_>>())
    }
}

/// The game hours a guard intent may stand unanswered: the march of the nearest free army (its
/// hops to the border, two days a hop: a foot army crosses about one state in one to two days)
/// plus two days to draw the line and settle. With no army known, two days (the fault is then
/// "no army", and it should surface fast).
pub fn guard_limit(hops: Option<u64>) -> GameHour {
    hops.map_or(2 * DAY, |h| (h as GameHour) * 2 * DAY + 2 * DAY)
}

/// The hour signal: what wakes the loop. The module's producer pushes hour, day, pause, resume and
/// speed events to the runtime's ring and posts its semaphore, so nothing polls; a runtime without
/// it (an older module, Linux, Windows, tests) polls the picture: each picture names its own hour,
/// and the loop decides only on a new one.
pub trait HourSignal {
    /// Blocks until the game hour moves on or `timeout` passes; the new hour when one came.
    fn wait(&self, timeout: std::time::Duration) -> Option<GameHour>;
}

/// The polling stand-in: sleeps `every`, then lets the loop read the picture (which knows the hour).
pub struct PollSignal {
    pub every: std::time::Duration,
}

impl HourSignal for PollSignal {
    fn wait(&self, timeout: std::time::Duration) -> Option<GameHour> {
        std::thread::sleep(self.every.min(timeout));
        None
    }
}

/// THE INPUT LANE of this process: every input-route call (a tool that takes a lease and is not
/// an in-process post or a pure read), from the player's calls, the old tick, the core's input
/// worker and the speed writer, runs under this one lock, so no key press or click ever
/// interleaves with another. Reentrant per thread (a worker's call may call the server again).
static INPUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
thread_local! {
    static INPUT_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Runs `f` holding the input lane (waits for it).
pub fn with_input<T>(f: impl FnOnce() -> T) -> T {
    if INPUT_DEPTH.with(|d| d.get()) > 0 {
        return f();
    }
    let _g = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    INPUT_DEPTH.with(|d| d.set(1));
    let out = f();
    INPUT_DEPTH.with(|d| d.set(0));
    out
}

/// Runs `f` holding the input lane if it is free now; None when another holds it.
pub fn try_with_input<T>(f: impl FnOnce() -> T) -> Option<T> {
    if INPUT_DEPTH.with(|d| d.get()) > 0 {
        return Some(f());
    }
    let _g = match INPUT_LOCK.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    INPUT_DEPTH.with(|d| d.set(1));
    let out = f();
    INPUT_DEPTH.with(|d| d.set(0));
    Some(out)
}

/// Whether a call takes the input lane: a lease-taking action, not an in-process batch, a
/// snapshot, a plan run (its own calls take it one by one) or a pure read.
pub fn is_input_call(name: &str, args: &Value) -> bool {
    // the clock (read or write) is never an input-lane call: a write is the module's speed post,
    // its keys' fallback is serialised by the server's own controller
    args.get("lease_token").is_some()
        && !matches!(
            name,
            "hoi4_orders" | "hoi4_snapshot" | "hoi4_plan_run" | "hoi4_input_lease" | "hoi4_time"
        )
}

/// The core is hosted by the server for the whole run (not inside a plan-run call): set while
/// the host runs it. The old tick then neither runs core hours nor the core's input orders.
pub static CORE_HOSTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The plan and lease the last plan-run call attached (the host core runs with them).
pub static ATTACH: std::sync::Mutex<Option<(std::path::PathBuf, String)>> =
    std::sync::Mutex::new(None);

/// A plan-run call attaches its plan and lease to the hosted core.
pub fn attach(plan: &std::path::Path, lease: &str) {
    *ATTACH.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((plan.to_path_buf(), lease.to_string()));
}

/// Runs the core beside a plan-run call (until `stop`): see [`run_core`].
pub fn run_beside(
    cores: &std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Core>>,
    key: &std::path::Path,
    tools: &(dyn Tools + Sync),
    plan: &(dyn Fn() -> Option<Value> + Sync),
    lease: &str,
    signal: &dyn HourSignal,
    stop: &std::sync::atomic::AtomicBool,
) -> usize {
    let l = || Some(lease.to_string());
    run_core(cores, key, tools, plan, &l, signal, stop, false)
}

/// The core's own loop: each signal (or poll) one `Core::hour`, its batches on a poster thread;
/// with `input_worker`, ONE input worker runs the core's input-route orders one at a time from
/// its own queue under the input lane, so no hour ever waits on a click. Before an input order
/// the worker sets the fastest speed whose game day holds the order's measured duration (the
/// writer raises it again once nothing waits).
#[allow(clippy::too_many_arguments)]
pub fn run_core(
    cores: &std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Core>>,
    key: &std::path::Path,
    tools: &(dyn Tools + Sync),
    plan: &(dyn Fn() -> Option<Value> + Sync),
    lease: &(dyn Fn() -> Option<String> + Sync),
    signal: &dyn HourSignal,
    stop: &std::sync::atomic::AtomicBool,
    input_worker: bool,
) -> usize {
    let mut hours = 0;
    // the poster: batches run here, so no core hour waits on a tool's settle read
    let (post_tx, post_rx) = std::sync::mpsc::channel::<PostBatch>();
    let (ans_tx, ans_rx) = std::sync::mpsc::channel::<PostAnswer>();
    let mut ans_rx = Some(ans_rx);
    // the newest game hour known (the hour ring's, else the newest picture's): the post's
    // staleness check reads it
    let newest = std::sync::atomic::AtomicI64::new(0);
    let newest = &newest;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Ok(mut b) = post_rx.recv() {
                // the run is over: batches still queued are not posted
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                // nothing is cut here by age: the core judged every order of the batch on the
                // picture of the hour it handed the batch over (judge_waiting), and what the
                // poster's own load would add is not a fact of the game
                let now = newest.load(std::sync::atomic::Ordering::Relaxed);
                let mut lags = batch_lags(&b, now);
                // batches queued behind a slow post go out together as one (a live 1939 war bed: 41 batches,
                // 23 answered by the bed's end, the rest waiting behind posts of 5 and 16 s)
                for more in post_rx.try_iter() {
                    lags.extend(batch_lags(&more, now));
                    if let (Some(a), Some(m)) = (
                        b.args["orders"].as_array_mut(),
                        more.args["orders"].as_array(),
                    ) {
                        a.extend(m.iter().cloned());
                    }
                    b.ids.extend(more.ids);
                }
                let t = Instant::now();
                let answer = if b.ids.is_empty() {
                    Ok(json!({"results": []}))
                } else {
                    tools.call("hoi4_orders", &b.args)
                };
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                if ans_tx
                    .send(PostAnswer {
                        ids: b.ids,
                        hour: b.hour,
                        answer,
                        ms,
                        lags,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        if input_worker {
            scope.spawn(move || input_loop(cores, key, tools, lease, stop, newest));
        }
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            if let Some(h) = signal.wait(std::time::Duration::from_millis(100)) {
                newest.fetch_max(h, std::sync::atomic::Ordering::Relaxed);
            }
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let Some(plan) = plan() else { continue };
            let Some(lease) = lease() else { continue };
            let lw = Instant::now();
            let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
            let Some(c) = guard.get_mut(key) else {
                continue;
            };
            c.lock_wait_ms += lw.elapsed().as_secs_f64() * 1000.0;
            c.beside = true;
            if let Some(rx) = ans_rx.take() {
                c.post = Some(post_tx.clone());
                c.answers = Some(rx);
            }
            let out = c.hour(tools, &plan, &lease);
            if let Some(h) = c.last_hour {
                newest.fetch_max(h, std::sync::atomic::Ordering::Relaxed);
            }
            match out {
                Ok(Some(rep)) => {
                    hours += 1;
                    eprintln!("[core] {}", rep.json());
                }
                Ok(None) => {}
                Err(e) => eprintln!("[core] {}", json!({"error": e.code, "message": e.message})),
            }
        }
        // the poster ends when the core lets go of its sender (it finishes the post in hand)
        if let Some(c) = cores.lock().unwrap_or_else(|e| e.into_inner()).get_mut(key) {
            c.post = None;
        }
        drop(post_tx);
    });
    // live (war start, 5.4 game days): the answers that came after the call's stop were thrown
    // away with the channel and the orders stayed in flight for good, so every pool's lane waited
    // for a verdict that never came (the same 51 orders "dropped" at each of 15 stops). Now the
    // poster has ended: its last answers are taken, and what it never posted ends as never_ran,
    // so the lanes decide again on the next call.
    let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = guard.get_mut(key) {
        let now = c.in_flight.values().map(|(_, h)| *h).max().unwrap_or(0);
        let late = c.take_answers(now);
        c.answers = None;
        let dropped: Vec<(String, Order, GameHour)> = std::mem::take(&mut c.in_flight)
            .into_iter()
            .map(|(id, (o, h))| (id, o, h))
            .collect();
        let tools: Vec<&str> = dropped.iter().map(|(_, o, _)| o.tool.as_str()).collect();
        eprintln!(
            "[core] {}",
            json!({"stop": true, "answered_at_stop": late.answered_orders, "in_flight_dropped_at_stop": tools.len(), "tools": tools})
        );
        for (_, o, h) in dropped {
            c.outcome(&o, h, Result_::Diverged("never_ran:run_call_ended".into()));
        }
        // the outbox never left the core: its orders are free to be decided again
        for (o, h) in std::mem::take(&mut c.outbox) {
            c.outcome(&o, h, Result_::Deferred("run_call_ended".into()));
        }
        for a in std::mem::take(&mut c.asking) {
            c.outcome(
                &a.order,
                a.queued,
                Result_::Deferred("run_call_ended".into()),
            );
        }
        // the input worker's orders still queued at the stop: never ran (decided again next
        // time). Without a worker the queue is the plan-run call's to run, and stays.
        for (o, h) in if input_worker {
            c.take_ui_queue()
        } else {
            Vec::new()
        } {
            c.outcome(&o, h, Result_::Diverged("never_ran:run_call_ended".into()));
        }
    }
    hours
}

/// The core's input worker: takes the core's input-route orders and runs them one at a time,
/// each under the input lane, never holding the cores lock while one runs.
fn input_loop(
    cores: &std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Core>>,
    key: &std::path::Path,
    tools: &(dyn Tools + Sync),
    lease: &(dyn Fn() -> Option<String> + Sync),
    stop: &std::sync::atomic::AtomicBool,
    newest: &std::sync::atomic::AtomicI64,
) {
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let Some(lease) = lease() else { continue };
        // one order at a time from the queue: what is still queued at the stop gets its outcome
        // there (run_core), never lost with a list in hand; a run of orders stays within the
        // hour's measured budget ([`Core::next_input`]), then gives the input to the picture
        let mut run_ms = 0.0;
        loop {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let next = {
                let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
                let Some(c) = guard.get_mut(key) else { break };
                let now = newest
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .max(c.last_hour.unwrap_or(0));
                let Some((o, h)) = c.next_input(run_ms, now) else {
                    break;
                };
                // a decision older than its kind's tolerance is not run: its lane decides again
                if !c.post_check(&o, now) {
                    continue;
                }
                let a = c.ui_args(&o, h, &lease);
                c.input_running = Some(o.tool.clone());
                (o, h, a)
            };
            let (o, h, args) = next;
            let t = Instant::now();
            // (the clock is never lowered for an input order: the game runs as fast as it can)
            let out = with_input(|| call_waiting_route(tools, &o.tool, &args, input_rank(&o)));
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            run_ms += ms;
            eprintln!(
                "[core] {}",
                json!({"input_order": o.tool, "ms": ms, "run_ms": run_ms, "ok": out.is_ok()})
            );
            let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = guard.get_mut(key) {
                c.input_running = None;
                c.input_ran_ms(&o.tool, ms);
                c.ui_ran(o, h, out);
            }
        }
    }
}

/// Runs the loop until `stop` says so: each signal (or poll) one `Core::hour`. Returns the reports.
pub fn run_hours(
    core: &mut Core,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    signal: &dyn HourSignal,
    stop: &dyn Fn(usize) -> bool,
) -> Result<Vec<HourReport>> {
    let mut out = Vec::new();
    let mut turns = 0;
    while !stop(turns) {
        turns += 1;
        if let Some(rep) = core.hour(tools, plan, lease)? {
            out.push(rep);
        }
        signal.wait(std::time::Duration::from_secs(1));
    }
    Ok(out)
}

/// A verdict row of the snapshot's `orders` section as an outcome (None: still pending).
fn verdict(v: &Value) -> Option<Result_> {
    let code = v["code"].as_str().unwrap_or("").to_string();
    match v["result"].as_str() {
        Some("applied") => Some(Result_::Applied),
        Some("refused") => Some(Result_::Refused(code)),
        Some("diverged") => Some(Result_::Diverged(code)),
        Some("never_ran") => Some(Result_::Diverged("never_ran".into())),
        _ => None,
    }
}

/// HOW OLD A DECISION MAY BE WHEN ITS ORDER IS POSTED, by the order's kind (its ownership family,
/// crate::ownership::family_of), in game hours, with why. An order is posted by the poster thread
/// or the input queue, possibly many game hours after the picture it was decided on; older than
/// its tolerance it is dropped and its lane decides again on the current picture.
pub const POST_TOLERANCE: &[(&str, GameHour, &str)] = &[
    ("army", 6, "a front's divisions move and fight by the hour: an order a quarter day old may meet positions that are gone"),
    ("fleets", 6, "fleets move by the hour: a mission or region chosen a quarter day ago may meet a fleet already elsewhere"),
    // a live 1939 war bed at speed: air orders reached the input 13-17 game hours after their
    // decision, behind the unit orders, and 322 were dropped at 12 hours; one wing stood by for
    // days while its order was decided again and dropped again
    ("air", DAY, "a region's air changes by the day and the air lane holds its own order a game day: an order that old still meets its wing and region"),
];
/// Every other kind (the economy's orders: research, construction, production, training, decisions,
/// politics, trade, events): its pools, slots and queues change at the daily tick.
pub const POST_TOLERANCE_OTHER: (GameHour, &str) =
    (DAY, "pools, slots and queues change at the game's daily tick: an order a game day old may spend what is gone");

/// A GROUP'S OWN PLAN ORDER (its front, its offensive arrow, the arrow's removal, its execute):
/// drawn over states, which change by the day, and its divisions follow the arrow by themselves.
/// (A campaign game: the removal of an empty successor arrow and the group's redraw were each
/// decided six times and each dropped at the post, 7-8 game hours old at speed, against the
/// army kind's 6: the group stood three days with no manned offensive.)
pub const POST_TOLERANCE_GROUP_PLAN: (GameHour, &str) =
    (DAY, "a group's front and offensive are drawn over states, which change by the day, and its divisions follow them by themselves");

/// THE EFFECT OF AN ORDER on its objects: two waiting orders on the same objects replace each
/// other only when this key is equal. A tool with several effects is told apart by its arguments:
/// the army plan's execute and stop are one switch, its mode, distribute, assign, clearing and
/// each arrow's removal are each their own; a fleet's region (added or removed) is per region; a
/// diplomatic act per action; any tool's `action`, `op` or `mode` argument separates its effects.
pub fn effect_key(o: &Order) -> String {
    let a = &o.args;
    let txt = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    match o.tool.as_str() {
        "hoi4_army_plan" => {
            let mut parts = Vec::new();
            if a.get("execute").is_some() {
                parts.push("execute".to_string());
            }
            for k in ["mode", "distribute", "assign", "clear_orders"] {
                if a.get(k).is_some() {
                    parts.push(k.to_string());
                }
            }
            if let Some(d) = a.get("delete_order") {
                parts.push(format!("delete_order:{}", txt(d)));
            }
            format!("{}|{}", o.tool, parts.join("+"))
        }
        "hoi4_fleet_region" => format!("{}|region:{}", o.tool, txt(&a["region"])),
        _ => {
            let parts: Vec<String> = ["action", "op", "mode"]
                .iter()
                .filter_map(|k| a.get(*k).map(|v| format!("{k}:{}", txt(v))))
                .collect();
            format!("{}|{}", o.tool, parts.join("+"))
        }
    }
}

fn draws_plan(o: &Order) -> bool {
    matches!(o.tool.as_str(), "hoi4_army_front" | "hoi4_army_offensive")
}

fn removes_plan(o: &Order) -> bool {
    o.tool == "hoi4_army_plan"
        && (o.args.get("delete_order").is_some() || o.args.get("clear_orders").is_some())
}

/// Whether `o` must post after `q` when both wait on the same objects: an execute or stop after a
/// drawing (it executes what is drawn), a drawing after a removal (delete before redraw). Other
/// effects (a distribute, an assignment) do not order each other.
pub fn must_follow(o: &Order, q: &Order) -> bool {
    (o.tool == "hoi4_army_plan" && o.args.get("execute").is_some() && draws_plan(q))
        || (draws_plan(o) && removes_plan(q))
}

/// WHAT THE HOUR'S PICTURE SAYS OF A WAITING ORDER (decided earlier, not yet posted). Its fate is a
/// function of the picture, never of the hour the poster happens to be free: an order whose objects
/// still stand as its decision found them is kept whatever its age; one whose objects are gone, whose
/// effect already shows, or whose input could not be read (UNKNOWN counts against it) is dropped,
/// and its lane decides again on this picture in this hour.
#[derive(Clone, Debug, PartialEq)]
pub enum Standing {
    /// the picture still shows what the order acts on; its inputs
    Holds(Value),
    /// dropped: verdict (gone, satisfied, unknown), reason, inputs
    Drop(&'static str, String, Value),
    /// a section it is judged on could not be read this hour (torn, in error, missing): UNKNOWN,
    /// so it is not posted this hour, and it is judged again on the next picture; it is dropped
    /// (unknown) only when the read stays unreadable past its kind's tolerance. One torn read
    /// never drops a whole batch. The section, inputs.
    Unread(String, Value),
    /// no test of its kind against the picture (or the picture does not read its objects): its
    /// kind's post tolerance applies ([`order_tolerance`])
    Unjudged,
}

/// The unit structure and move orders the units world judges ([`standing`]): their objects are
/// the armies read's armies, divisions and divisions of no army.
pub fn judged_on_world(tool: &str) -> bool {
    matches!(
        tool,
        "hoi4_army_create"
            | "hoi4_army_assign"
            | "hoi4_army_move"
            | "hoi4_army_detach"
            | "hoi4_army_group_create"
    )
}

/// Every land kind the picture judges ([`standing`]): on the units world or on the plans read.
pub fn judged_by_picture(tool: &str) -> bool {
    judged_on_world(tool) || judged_on_plan(tool)
}

/// The land kinds the picture judges on the armies read's formations and their battle plans
/// (fronts, offensive arrows, their execution), not on the units world: [`plan_standing`].
pub fn judged_on_plan(tool: &str) -> bool {
    matches!(
        tool,
        "hoi4_army_front"
            | "hoi4_army_offensive"
            | "hoi4_army_plan"
            | "hoi4_army_merge"
            | "hoi4_army_split"
            | "hoi4_army_fallback"
            | "hoi4_army_area_defense"
            | "hoi4_army_gather"
            | "hoi4_army_naval_invasion"
            | "hoi4_army_paradrop"
    )
}

/// One formation of the armies read by name (an army, else an army group): its divisions (an
/// army's count; a group's, its armies' sum) and its plan entries (fronts with their arrows).
fn formation_read<'a>(body: &'a Value, name: &str) -> Option<(u64, Vec<&'a Value>)> {
    let armies = body["armies"].as_array()?;
    let count = |a: &Value| {
        a["division_count"]
            .as_u64()
            .unwrap_or_else(|| a["divisions"].as_array().map_or(0, |d| d.len() as u64))
    };
    let plan = |p: &'a Value| p.as_array().map(|x| x.iter().collect()).unwrap_or_default();
    if let Some(a) = armies.iter().find(|a| a["army"].as_str() == Some(name)) {
        return Some((count(a), plan(&a["plan"])));
    }
    let g = body["army_groups"]
        .as_array()?
        .iter()
        .find(|g| g["army_group"].as_str() == Some(name))?;
    let n = armies
        .iter()
        .filter(|a| a["army_group"].as_str() == Some(name))
        .map(count)
        .sum();
    Some((n, plan(&g["plan"])))
}

/// [`Standing`] of a plan-kind order ([`judged_on_plan`]) on the armies read. Its formation (the
/// army or group it names; a merge's source and target) must stand in the read, with divisions
/// for an order that moves or fights them; else it is gone. Its effect showing makes it
/// satisfied: an arrow to its state already drawn, the plan already executing (or stopped), the
/// named plan order already removed, the plan already clear. Otherwise it holds.
fn plan_standing(o: &Order, body: &Value, read_hour: GameHour) -> Standing {
    let a = &o.args;
    if body["armies"].as_array().is_none() {
        return Standing::Unread(
            "armies".into(),
            json!({"unread": {"armies": "no armies list"}, "read_hour": read_hour}),
        );
    }
    if o.tool == "hoi4_army_merge" {
        let (Some(src), Some(dst)) = (a["source"].as_str(), a["target"].as_str()) else {
            return Standing::Drop("unknown", "source_or_target".into(), json!({"args": a}));
        };
        let (s, t) = (formation_read(body, src), formation_read(body, dst));
        let inputs = json!({"source": src, "target": dst, "source_read": s.is_some(), "target_read": t.is_some(), "read_hour": read_hour});
        return match (s, t) {
            (None, _) => Standing::Drop("gone", "source_absent".into(), inputs),
            (_, None) => Standing::Drop("gone", "target_absent".into(), inputs),
            _ => Standing::Holds(inputs),
        };
    }
    let Some(name) = a["army"].as_str() else {
        return Standing::Drop("unknown", "army".into(), json!({"args": a}));
    };
    let Some((divisions, plan)) = formation_read(body, name) else {
        return Standing::Drop(
            "gone",
            "formation_absent".into(),
            json!({"formation": name, "read_hour": read_hour}),
        );
    };
    let arrows: Vec<&Value> = plan
        .iter()
        .flat_map(|p| p["offensives"].as_array().into_iter().flatten())
        .collect();
    let executing: Vec<bool> = plan
        .iter()
        .copied()
        .chain(arrows.iter().copied())
        .map(|p| p["executing"].as_bool().unwrap_or(false))
        .collect();
    let mut inputs = json!({"formation": name, "divisions": divisions, "plan_orders": plan.len(), "arrows": arrows.len(),
        "executing": executing.iter().filter(|x| **x).count(), "read_hour": read_hour});
    if divisions == 0 && !removes_plan(o) {
        return Standing::Drop("gone", "formation_empty".into(), inputs);
    }
    match o.tool.as_str() {
        "hoi4_army_offensive" => {
            let target = a["state_id"].as_u64();
            inputs["state"] = json!(target);
            let drawn = target.is_some()
                && arrows.iter().any(|x| {
                    x["target"]["states"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|s| s.as_u64() == target)
                });
            if drawn {
                return Standing::Drop("satisfied", "arrow_to_state_drawn".into(), inputs);
            }
        }
        "hoi4_army_plan" => {
            if let Some(d) = a.get("delete_order") {
                let id = d.as_u64();
                inputs["delete_order"] = d.clone();
                let there = id.is_some()
                    && plan
                        .iter()
                        .copied()
                        .chain(arrows.iter().copied())
                        .any(|p| p["id"].as_u64() == id);
                if !there {
                    return Standing::Drop("satisfied", "plan_order_absent".into(), inputs);
                }
            } else if a.get("clear_orders").is_some() {
                if plan.is_empty() {
                    return Standing::Drop("satisfied", "plan_clear".into(), inputs);
                }
            } else if let Some(run) = a["execute"].as_bool() {
                // an empty plan holds: a drawing waits before it (must_follow)
                if !executing.is_empty() && executing.iter().all(|x| *x == run) {
                    return Standing::Drop(
                        "satisfied",
                        if run {
                            "plan_executing"
                        } else {
                            "plan_stopped"
                        }
                        .into(),
                        inputs,
                    );
                }
            }
        }
        _ => {}
    }
    Standing::Holds(inputs)
}

/// The units world of a picture (the shared assessment the units lane decides on).
fn world_of(pic: &Picture, plan: &Value) -> crate::exec_units::world::World {
    let dp = crate::exec_units::core_lane::picture(pic);
    crate::exec_units::world::World::from_picture(
        &dp,
        &crate::exec_units::world::TemplateBook::from_plan(plan),
        plan,
    )
}

/// [`Standing`] of one waiting order. Any order whose expected effect the picture already shows is
/// satisfied. A unit order ([`judged_by_picture`]) is judged on the armies read: a creation or an
/// assignment holds while its state has divisions of no army (and the named army exists); a move
/// or a detach while its army exists and some of its divisions are still in that army (a move: not
/// all of them at its province already); a group's creation while its armies exist and are not all
/// in the group already. A plan kind ([`judged_on_plan`]: fronts, arrows, execution, removals,
/// merges, fallbacks and the other formation orders) is judged on the armies read's formations and
/// plans ([`plan_standing`]). `world` is None when the picture has no armies read: unjudged.
pub fn standing(
    o: &Order,
    world: Option<&crate::exec_units::world::World>,
    pic: &Picture,
) -> Standing {
    if o.expect.as_ref().and_then(|e| e.holds(pic)) == Some(true) {
        return Standing::Drop(
            "satisfied",
            "the picture shows its expected effect".into(),
            json!({"hour": pic.hour}),
        );
    }
    if !judged_by_picture(&o.tool) {
        return Standing::Unjudged;
    }
    let Some(sec) = pic.sections.get("armies") else {
        return Standing::Unjudged;
    };
    let read_hour = sec.hour;
    if let Some(e) = &sec.error {
        return Standing::Unread(
            "armies".into(),
            json!({"unread": {"armies": e}, "read_hour": read_hour}),
        );
    }
    if judged_on_plan(&o.tool) {
        return plan_standing(o, &sec.body, read_hour);
    }
    let Some(w) = world else {
        return Standing::Unjudged;
    };
    let a = &o.args;
    let army = a["army"].as_str();
    let army_known = |name: &str| w.army_index.contains_key(name);
    match o.tool.as_str() {
        "hoi4_army_create" | "hoi4_army_assign" => {
            let Some(state) = a["state_id"].as_u64().map(|x| x as u32) else {
                return Standing::Drop("unknown", "state_id".into(), json!({"args": a}));
            };
            let free = w
                .unassigned
                .iter()
                .filter(|i| w.divs[**i].state == Some(state))
                .count();
            let inputs = json!({"state": state, "divisions_of_no_army": free, "army": army, "army_read": army.map(army_known), "read_hour": read_hour});
            if free == 0 {
                return Standing::Drop("gone", "no_division_of_no_army_in_state".into(), inputs);
            }
            if army.is_some_and(|n| !army_known(n)) {
                return Standing::Drop("gone", "army_absent".into(), inputs);
            }
            Standing::Holds(inputs)
        }
        "hoi4_army_move" | "hoi4_army_detach" => {
            let Some(name) = army else {
                return Standing::Drop("unknown", "army".into(), json!({"args": a}));
            };
            if !army_known(name) {
                return Standing::Drop(
                    "gone",
                    "army_absent".into(),
                    json!({"army": name, "read_hour": read_hour}),
                );
            }
            let listed: Vec<&str> = a["divisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let still: Vec<usize> = listed
                .iter()
                .filter_map(|d| w.div_index.get(*d).copied())
                .filter(|i| w.divs[*i].army.as_deref() == Some(name))
                .collect();
            let mut inputs = json!({"army": name, "listed": listed.len(), "still_in_army": still.len(), "read_hour": read_hour});
            if still.is_empty() {
                return Standing::Drop("gone", "divisions_left_army".into(), inputs);
            }
            if o.tool == "hoi4_army_move" {
                let target = a["province_id"].as_u64().map(|x| x as u32);
                if let Some(why) = w.unread.get("divisions") {
                    inputs["unread"] = json!({"divisions": why});
                    return Standing::Unread("divisions".into(), inputs);
                }
                let there = still
                    .iter()
                    .filter(|i| target.is_some() && w.divs[**i].province == target)
                    .count();
                inputs["at_target"] = json!(there);
                inputs["province"] = json!(target);
                if there == still.len() {
                    return Standing::Drop("satisfied", "divisions_at_target".into(), inputs);
                }
            }
            Standing::Holds(inputs)
        }
        "hoi4_army_group_create" => {
            let armies: Vec<&str> = a["armies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let known: Vec<&str> = armies.iter().copied().filter(|n| army_known(n)).collect();
            let group = a["group"].as_str();
            let groups: BTreeSet<Option<&str>> = known
                .iter()
                .map(|n| w.armies[w.army_index[*n]].group.as_deref())
                .collect();
            let inputs = json!({"armies": armies.len(), "armies_read": known.len(), "group": group, "groups_read": groups, "read_hour": read_hour});
            if known.len() < armies.len() || armies.is_empty() {
                return Standing::Drop("gone", "army_absent".into(), inputs);
            }
            let together = groups.len() == 1
                && groups
                    .iter()
                    .next()
                    .is_some_and(|g| g.is_some() && (group.is_none() || *g == group));
            if together {
                return Standing::Drop("satisfied", "armies_in_one_group".into(), inputs);
            }
            Standing::Holds(inputs)
        }
        _ => Standing::Unjudged,
    }
}

/// Whether an order is an army group's own plan order (its object is the group).
pub fn is_group_plan(o: &Order) -> bool {
    o.objects.iter().any(|x| x.starts_with("army_group:"))
}

/// Whether an order is a battle-plan order (front, offensive, execute or another plan order),
/// whatever army or group it names: moves and detaches keep the army kind's tolerance.
pub fn is_plan_order(o: &Order) -> bool {
    matches!(
        o.tool.as_str(),
        "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan"
    )
}

/// The post tolerance of one order: a group's own plan order by [`POST_TOLERANCE_GROUP_PLAN`],
/// every other by its tool's kind ([`post_tolerance`]).
pub fn order_tolerance(o: &Order) -> (&'static str, GameHour, &'static str) {
    if is_group_plan(o) {
        return (
            "army_group",
            POST_TOLERANCE_GROUP_PLAN.0,
            POST_TOLERANCE_GROUP_PLAN.1,
        );
    }
    // AN ARMY'S OWN PLAN ORDER (its front, its offensive, its execute or plan order) is drawn over
    // states as the group's is, by the same rule (a campaign game: 110 army-level plan, front and
    // offensive orders dropped at the army kind's 6 hours while the group's went at a day; each
    // decided again later on a picture already older)
    if is_plan_order(o) {
        return (
            "army_plan",
            POST_TOLERANCE_GROUP_PLAN.0,
            POST_TOLERANCE_GROUP_PLAN.1,
        );
    }
    post_tolerance(&o.tool)
}

/// The kind of an order for its post tolerance, the tolerance and why.
pub fn post_tolerance(tool: &str) -> (&'static str, GameHour, &'static str) {
    let kind = crate::ownership::family_of(tool).map_or("other", |f| f.name);
    POST_TOLERANCE.iter().find(|(k, _, _)| *k == kind).map_or(
        (kind, POST_TOLERANCE_OTHER.0, POST_TOLERANCE_OTHER.1),
        |(k, t, w)| (k, *t, w),
    )
}

/// An end no lane and no rule accounts for: an order dropped for its age with its lane not asked
/// (`stale_at_post:<d>:<n>` with neither `:asked` nor `:withdrawn`). Counted per hour
/// ([`HourReport::unaccounted`]); the delivery property holds it at 0 under every schedule.
pub fn unaccounted_end(r: &Result_) -> bool {
    matches!(r, Result_::Deferred(w) if w.starts_with("stale_at_post:") && !w.ends_with(":asked") && !w.ends_with(":withdrawn"))
}

/// An order past its kind's tolerance whose lane is asked again ([`Core::ask_again`]): the order,
/// its place in the outbox (None: it came from the input queue), the staleness it was cut with.
#[derive(Debug)]
pub struct Asked {
    pub order: Order,
    pub queued: GameHour,
    pub place: Option<usize>,
    pub stale: StaleOrder,
}

/// An order dropped at its post because its decision was older than its kind's tolerance.
#[derive(Clone, Debug, PartialEq)]
pub struct StaleOrder {
    pub id: String,
    pub tool: String,
    pub kind: &'static str,
    pub decided: GameHour,
    pub now: GameHour,
    pub tolerance: GameHour,
}

/// THE LAG AT POST TIME of one batch: `now` is the newest game hour known (the hour ring's, else
/// the newest picture's; 0: unknown, lag 0); per order (kind, game hours since the batch was handed
/// over). Pure; it cuts nothing (the hour's picture judged the batch: [`Core::judge_waiting`]).
pub fn batch_lags(b: &PostBatch, now: GameHour) -> Vec<(&'static str, GameHour)> {
    let lag = if now > 0 { (now - b.hour).max(0) } else { 0 };
    b.args["orders"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| {
            (
                post_tolerance(o["tool"].as_str().unwrap_or_default()).0,
                lag,
            )
        })
        .collect()
}

/// THE OWNERSHIP GATE of the core's orders (crate::ownership): an order of a family another
/// engine or lane owns under `facts` is refused with its `ownership_violation` row (tool, owner,
/// producer `core:<lane>`); an order a delegate lane sends under its owner's name passes; a tool
/// of no family passes. Pure.
pub fn ownership_gate(
    orders: Vec<Order>,
    facts: crate::ownership::Facts,
) -> (Vec<Order>, Vec<(Order, Value)>) {
    let (mut pass, mut refused) = (Vec::new(), Vec::new());
    for o in orders {
        let producer = format!("core:{}", o.lane);
        match crate::ownership::owner_of_order(o.lane, &o.tool, facts) {
            Some(own)
                if own != producer
                    && !crate::ownership::delegate_of(o.lane, facts)
                        .is_some_and(|d| d.owner == own && d.sends.contains(&o.tool.as_str())) =>
            {
                let row = json!({"fault": "ownership_violation", "tool": o.tool, "owner": own, "producer": producer,
                    "family": crate::ownership::family_of(&o.tool).map(|f| f.name)});
                refused.push((o, row));
            }
            _ => pass.push(o),
        }
    }
    (pass, refused)
}

/// The longest order id the batch tool takes (its schema's `id` maxLength); the server joins the
/// batch's request id and the order id into the order's journal request id (at most 96 bytes).
pub const WIRE_ID_MAX: usize = 48;

/// AN ORDER'S ID ON THE WIRE of a batch: the id itself when short enough, else its head and a
/// hash of the whole ([`WIRE_ID_MAX`] bytes; stable, so answers and verdicts map back). A live war
/// bed: 344 air orders with ids of up to 96 bytes were refused "Invalid request_id" by the journal
/// (run:hour:id over 96 bytes), and their lanes held them as refused for their cause.
pub fn wire_id(id: &str) -> String {
    if id.len() <= WIRE_ID_MAX {
        return id.to_string();
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    let tail = format!(".{:016x}", h.finish());
    let head: String = id.chars().take(WIRE_ID_MAX - tail.len()).collect();
    format!("{head}{tail}")
}

/// One batch for the poster thread (the core hour posts it and moves on).
pub struct PostBatch {
    pub args: Value,
    pub ids: Vec<String>,
    pub hour: GameHour,
}

/// The poster's answer to one batch, taken by the next core hour.
pub struct PostAnswer {
    pub ids: Vec<String>,
    pub hour: GameHour,
    pub answer: Result<Value>,
    pub ms: f64,
    /// the lag of the orders posted (kind, game hours from the batch's hand-over to the post)
    pub lags: Vec<(&'static str, GameHour)>,
}

/// What one send gave back: receipts, how many went alone, and the orders without a receipt.
#[derive(Default)]
struct SendReport {
    /// orders handed to the poster thread this hour (their receipts come to a later hour)
    posted: usize,
    /// poster answers taken, and the slowest one's wall ms (spent on the poster, not the hour)
    answers: usize,
    /// orders carried by the answers taken (posted = answered + in flight + dropped at stop)
    answered_orders: usize,
    ms_max: f64,
    receipts: usize,
    /// receipts that were already final (applied or refused at the post): no verdict follows
    settled: usize,
    /// receipts refused (or diverged) at the post
    refused: usize,
    alone: usize,
    queued: usize,
    missing: Vec<(String, String)>,
}

impl SendReport {
    fn add(&mut self, o: SendReport) {
        self.posted += o.posted;
        self.answers += o.answers;
        self.answered_orders += o.answered_orders;
        self.ms_max = self.ms_max.max(o.ms_max);
        self.receipts += o.receipts;
        self.settled += o.settled;
        self.refused += o.refused;
        self.alone += o.alone;
        self.queued += o.queued;
        self.missing.extend(o.missing);
    }
}

/// Order kinds that post through the in-process module: when the batch could not run one in
/// process it is NOT sent by the input instead (a posted line is judged later from the armies
/// read; a live 1939 war bed: offensives 3.4-6.5 s, training up to 20 s, decisions 9 s and diplomacy acts
/// 11-14 s by the input, 40-200 game hours each at the top speed, holding the server's other
/// calls). They go again by their lane after a game day. Other kinds the server refuses
/// `ui_route_only` (a create that absorbs an army, a landing by army) keep the slow path.
///
/// Only kinds with a module command for every use: a NEW plain offensive line has none yet (only
/// a spearhead or a replaced path do), and training, decisions and diplomacy acts may still need
/// the panel: those keep the input route and count as work that does not fit (the speed writer
/// steps down while they wait).
pub const NO_INPUT_FALLBACK: &[&str] = &[
    "hoi4_army_front",
    "hoi4_army_area_defense",
    "hoi4_army_plan",
];

/// The core.
pub struct Core {
    /// the run's id, prefix of every request_id
    pub run: String,
    builder: PictureBuilder,
    lanes: Vec<Box<dyn Lane>>,
    rules: Vec<Box<dyn Rule>>,
    pub ledger: Ledger,
    pub mem: BTreeMap<String, Value>,
    pending: Vec<Sent>,
    outcomes: BTreeMap<&'static str, Vec<Outcome>>,
    last_hour: Option<GameHour>,
    last_loop_ms: f64,
    record: Option<PathBuf>,
    pub speed: SpeedPolicy,
    pub support: Support,
    /// the server answered `hoi4_orders` (None: not tried yet)
    batch: Option<bool>,
    /// on its own thread beside the old tick: orders with no in-process route are queued for the
    /// slow path instead of sent alone (they need the input, which the slow path owns)
    pub beside: bool,
    ui_queue: Vec<(Order, GameHour)>,
    /// orders judged from same-hour pictures since the last hour's report
    judged_between: usize,
    /// orders closed as never_seen while batched (their verdict may still come: applied once when it does)
    faulted: Vec<Order>,
    unanswered_total: usize,
    late_verdicts: usize,
    deferred_kept: usize,
    /// orders whose receipt was final at the send: the server hands their result over once more
    /// in the orders section (`at_send: true`), where they are judged and recorded
    settled: BTreeMap<String, (Order, Result_, GameHour)>,
    /// the poster thread (run_beside): batches go out without the hour waiting on the tools'
    /// settle reads; the answers come back to the next hour
    post: Option<std::sync::mpsc::Sender<PostBatch>>,
    answers: Option<std::sync::mpsc::Receiver<PostAnswer>>,
    in_flight: BTreeMap<String, (Order, GameHour)>,
    /// answers taken between hours, reported with the next hour
    carry: SendReport,
    /// wall time outside the hours, reported on the next row: since the last row ended, the
    /// same-hour pictures (count, ms), the cheap clock probes that found no new hour, the wait for
    /// the cores lock (run_beside)
    row_ended: Option<Instant>,
    same_hour: (usize, f64),
    probes: (usize, f64),
    pub lock_wait_ms: f64,
    /// the wall the last hour's clock write took (left out of the core's work per hour)
    last_speed_write_ms: f64,
    /// a clock write not read back yet: asked again every hour until it is (target, failures)
    speed_unwritten: Option<(Value, u32)>,
    /// the input order the worker runs now, and each input tool's measured wall ms (smoothed)
    pub input_running: Option<String>,
    pub input_cost: BTreeMap<String, f64>,
    /// THE INPUT ROUTE PER TOOL, by the batch's answers: true once an answer sent one of its
    /// orders to the input route (`ui_route_only`; it stays: the route is the order's, so the tool
    /// may go there again), false while every answer ran it in process ([`Core::take_outbox`])
    pub input_route: BTreeMap<String, bool>,
    /// the input worker's run yielded to the picture (over the hour's budget, or a long order
    /// held behind a lower tier), the wall of orders that ran over the hour alone, and the long
    /// orders already given a row (one row each)
    input_yields: usize,
    input_over_ms: f64,
    input_long_noted: BTreeSet<String>,
    /// the session type of the newest picture (single_player, host, client, unknown): the clock
    /// is the core's only in single player ([`clock_ours`])
    pub session: String,
    /// the last clock intent turned into a row because the clock is not ours: (intent, hour)
    clock_row: Option<(String, GameHour)>,
    /// load shedding: per lane, its decide's smoothed wall ms, the game hours it has been skipped
    /// running, and its last two due hours (the gap tells a daily lane)
    lane_cost: BTreeMap<&'static str, f64>,
    shed_hours: BTreeMap<&'static str, GameHour>,
    lane_due: BTreeMap<&'static str, (GameHour, GameHour)>,
    /// the game hour each order waiting in the input queue was decided on (its post's staleness)
    decided: BTreeMap<String, GameHour>,
    /// the units-hosted fact of the ownership gate; None: this core runs its units lane, or the server says so (the core hosted,
    /// or a plan-run call beside it)
    pub units_hosted: Option<bool>,
    /// picture-to-post lag in game hours by kind since the last row (lag -> orders)
    post_lag: BTreeMap<&'static str, BTreeMap<GameHour, u32>>,
    /// the game's refusals at the post (tool, code, hour)
    refusals: Vec<Value>,
    /// verdict records of the judging (written with the hour's records)
    judge_records: Vec<Value>,
    /// the pause told apart by what began it (see [`PauseWatch`]), and its faults for the next row
    pub pause: PauseWatch,
    pause_faults: Vec<String>,
    /// an event the last picture showed open (the game's own reason for a pause)
    open_window: Option<String>,
    /// THE OUTBOX: orders decided while the poster had a batch in hand, with their decision hour.
    /// They are not pending in the game (no rule holds a new decision for them): a newer decision
    /// of the same kind on the same objects replaces one; one older than its kind's tolerance is
    /// cut (its lane decides again); the rest go as the next batch when the poster is free
    outbox: Vec<(Order, GameHour)>,
    /// the own decision hour of an outbox order that took a replaced one's place (its queue hour is the old one's)
    decided_at: BTreeMap<String, GameHour>,
    /// per order kind (`post_tolerance`), the last game hour an order of it was decided
    decided_kinds: BTreeMap<&'static str, GameHour>,
    /// per share (lane and order kind, [`share_of`]), the game hour since which it has had orders
    /// waiting with none of its own posted (the starvation bound: [`STARVE_HOURS`]); a newer
    /// decision replacing a waiting one keeps the share's start
    lane_wait: BTreeMap<Share, GameHour>,
    /// the poster's wall ms per order, smoothed (the batch's cap)
    order_ms: f64,
    /// the game's speed at the last picture
    last_speed: Option<u8>,
    /// counts for the hour's row
    superseded: usize,
    stale_cut: usize,
    stale_prev: usize,
    /// orders past their kind's tolerance whose lane is asked again on the current picture
    /// ([`Core::ask_again`]); each ends confirmed, replaced, refused or withdrawn when its lane
    /// runs ([`Core::settle_asked`]), kept while the lane is shed
    asking: Vec<Asked>,
    /// stale cuts no lane answered this hour (the row's `unaccounted`: 0 by construction)
    unaccounted: usize,
    /// waiting orders the latest picture judged holding ([`standing`]), with whether their row
    /// "kept_by_picture" (past their kind's tolerance) was written
    held_by_picture: BTreeMap<String, bool>,
    /// the waiting orders whose judging read could not be read this hour ([`Standing::Unread`]):
    /// held back from the poster and the input until the next picture
    unread_now: BTreeSet<String>,
    picture_cut: usize,
    post_cap: Option<usize>,
    /// game hours a row covers, smoothed (the keep-up judgement)
    hours_a_row: f64,
    /// the input's day row (lanes posted, waits, busy share, orders past their validity)
    input_day: crate::input_day::InputDay,
    /// the orders counted since the last row ended, and the last row's rates (decided, sent,
    /// verified per game hour) for the outbox numbers and the speed rule
    row_counts: RowCounts,
    last_rates: Option<(f64, f64, f64)>,
    /// the last finished row's input budget (yields, ms past the hour) for the outbox numbers
    last_input: (usize, f64),
    /// THE PLAN'S LATE DATED ROWS (`note_dated`): the planner's newest `[dated]` row per lane:row
    /// read from the feed after `dated_seq`, and the newest hour any was named
    dated: BTreeMap<String, Value>,
    dated_seq: u64,
    /// the hour of the last `speed_hold` row put in the decision record
    hold_recorded: Option<GameHour>,
    /// THE BACKLOG SPEED RULE's memory (crate::plan_run::BacklogRule): the speed writer's input
    /// when the rule is on (plan speed.rule "backlog" or the session's setting); keep_up otherwise
    pub backlog: crate::plan_run::BacklogRule,
}

/// THE STARVATION BOUND: a share (a lane's orders of one kind, [`share_of`]) whose orders have
/// waited this many game hours with none of them posted goes before every value (oldest wait
/// first), so no lane and no kind within a lane waits longer while another floods. (A Polish war
/// bed: a group's daily redistribution over its fronts, value under the hourly pocket moves of
/// its own lane, was decided 12 times and never posted: every batch the lane got went to moves,
/// and each move posted restarted the whole lane's wait.)
pub const STARVE_HOURS: GameHour = 3;

/// A fair share of the outbox: (lane, order kind by [`order_tolerance`]). A group's plan order,
/// an army's plan order and a division move of the same lane are three shares.
pub type Share = (&'static str, &'static str);

/// Orders with the hour each was decided, as the outbox holds them; a split returns (taken, rest).
pub type Queued = Vec<(Order, GameHour)>;

/// The share an order waits in.
pub fn share_of(o: &Order) -> Share {
    (o.lane, order_tolerance(o).0)
}

/// A batch is cut to what the poster runs in this many game hours of wall at the game's speed
/// (the unit orders' tolerance: an order at the batch's tail still meets its picture), and never
/// to fewer than [`POST_CAP_MIN`] orders.
pub const POST_SPAN_HOURS: f64 = 6.0;
pub const POST_CAP_MIN: usize = 4;

/// The chains an order belongs to: the formations it names (its army or group, a merge's source
/// and target) and its objects. Two waiting orders that share a chain reach the game in the order
/// they were decided ([`pick_batch`]): a front, an arrow or an execute of an army never passes an
/// older move of its divisions, a newer move never lands before an older one of the same division.
pub fn chains_of(o: &Order) -> Vec<String> {
    let mut k: Vec<String> = o.objects.clone();
    let a = &o.args;
    let armies = a
        .get("armies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for x in ["army", "source", "target"]
        .iter()
        .filter_map(|f| a.get(*f).and_then(Value::as_str))
        .chain(armies)
    {
        k.push(format!("army:{x}"));
    }
    for x in ["army_group", "group"]
        .iter()
        .filter_map(|f| a.get(*f).and_then(Value::as_str))
    {
        k.push(format!("army_group:{x}"));
    }
    k.sort();
    k.dedup();
    k
}

/// THE BATCH'S ORDER AND CAP from the outbox (pure). Rank: the [`post_tier`] first (urgent
/// classes before the rest, every order raised by its wait over its own tolerance); within a tier
/// starved shares first (waited at least
/// [`STARVE_HOURS`] since `lane_wait`), in turns: every starved share's best order before any
/// share's second, oldest wait first within a turn; then value, highest first; then the decision
/// hour, oldest first; ties keep the order given. THE DECISION ORDER WITHIN A CHAIN ([`chains_of`])
/// binds the rank: `queue` comes in decision order (the outbox), and an order is taken only when
/// every older order of its chains is taken before it, in this batch or an earlier one; an order
/// in `held` (its read unread this hour) is never taken and holds its chains' younger orders.
/// Returns (batch in post order, rest in decision order).
pub fn pick_batch(
    queue: Vec<(Order, GameHour)>,
    now: GameHour,
    lane_wait: &BTreeMap<Share, GameHour>,
    cap: Option<usize>,
) -> (Queued, Queued) {
    pick_batch_holding(queue, &BTreeSet::new(), now, lane_wait, cap)
}

/// [`pick_batch`] with the orders the hour holds back (unread) blocking their chains.
pub fn pick_batch_holding(
    queue: Vec<(Order, GameHour)>,
    held: &BTreeSet<String>,
    now: GameHour,
    lane_wait: &BTreeMap<Share, GameHour>,
    cap: Option<usize>,
) -> (Queued, Queued) {
    let starved = |o: &Order| {
        lane_wait
            .get(&share_of(o))
            .filter(|&&w| now - w >= STARVE_HOURS)
            .copied()
    };
    let mut by_rank: Vec<usize> = (0..queue.len()).collect();
    by_rank.sort_by(|&i, &j| {
        let ((a, da), (b, db)) = (&queue[i], &queue[j]);
        b.value
            .partial_cmp(&a.value)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(da.cmp(db))
    });
    // the starved shares take turns: an order's turn is its place within its share
    let mut seen: BTreeMap<Share, usize> = BTreeMap::new();
    let turns: BTreeMap<usize, Option<(usize, GameHour)>> = by_rank
        .iter()
        .map(|&i| {
            let o = &queue[i].0;
            (
                i,
                starved(o).map(|w| {
                    let k = seen.entry(share_of(o)).or_insert(0);
                    *k += 1;
                    (*k, w)
                }),
            )
        })
        .collect();
    // the tier first ([`post_tier`]: urgency raised by the wait since the order's place in the
    // outbox, which a newer decision replacing it keeps), the starved shares' turns within it
    let tier: Vec<i64> = queue.iter().map(|(o, d)| post_tier(o, now - d)).collect();
    by_rank.sort_by(|i, j| {
        tier[*i].cmp(&tier[*j]).then(match (&turns[i], &turns[j]) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
    });
    // each chain's waiting orders, oldest decision first
    let keys: Vec<Vec<String>> = queue.iter().map(|(o, _)| chains_of(o)).collect();
    let mut chain: BTreeMap<&str, VecDeque<usize>> = BTreeMap::new();
    for (i, ks) in keys.iter().enumerate() {
        for k in ks {
            chain.entry(k.as_str()).or_default().push_back(i);
        }
    }
    let n = cap.map_or(queue.len(), |c| c.min(queue.len()));
    let mut taken: Vec<usize> = Vec::new();
    let mut is_taken = vec![false; queue.len()];
    while taken.len() < n {
        let next = by_rank.iter().copied().find(|&i| {
            !is_taken[i]
                && !held.contains(&queue[i].0.id)
                && keys[i]
                    .iter()
                    .all(|k| chain[k.as_str()].front() == Some(&i))
        });
        let Some(i) = next else { break };
        is_taken[i] = true;
        taken.push(i);
        for k in &keys[i] {
            if let Some(c) = chain.get_mut(k.as_str()) {
                c.pop_front();
            }
        }
    }
    let mut slots: Vec<Option<(Order, GameHour)>> = queue.into_iter().map(Some).collect();
    let batch = taken.iter().filter_map(|&i| slots[i].take()).collect();
    let rest = slots.into_iter().flatten().collect();
    (batch, rest)
}

/// One batch from the outbox by [`pick_batch`], and the shares' waits kept (pure but for
/// `waits`): a share with an order posted waits no more; a share still waiting keeps its start
/// (a newer decision replacing a waiting one does not restart it); one with nothing left is
/// forgotten after a day. Returns (batch, rest).
pub fn take_share(
    fresh: Vec<(Order, GameHour)>,
    now: GameHour,
    waits: &mut BTreeMap<Share, GameHour>,
    cap: Option<usize>,
) -> (Queued, Queued) {
    take_share_holding(fresh, &BTreeSet::new(), now, waits, cap)
}

/// [`take_share`] with the orders the hour holds back blocking their chains ([`pick_batch_holding`]).
pub fn take_share_holding(
    fresh: Vec<(Order, GameHour)>,
    held: &BTreeSet<String>,
    now: GameHour,
    waits: &mut BTreeMap<Share, GameHour>,
    cap: Option<usize>,
) -> (Queued, Queued) {
    let (batch, rest) = pick_batch_holding(fresh, held, now, waits, cap);
    for (o, _) in &batch {
        waits.remove(&share_of(o));
    }
    let waiting: BTreeSet<Share> = rest.iter().map(|(o, _)| share_of(o)).collect();
    for s in &waiting {
        waits.entry(*s).or_insert(now);
    }
    waits.retain(|s, w| waiting.contains(s) || now - *w < DAY);
    (batch, rest)
}

/// The batch's cap: what the poster runs in [`POST_SPAN_HOURS`] game hours of wall (`hour_ms`)
/// at its measured ms per order; None while either is unknown.
pub fn post_cap(hour_ms: Option<f64>, order_ms: f64) -> Option<usize> {
    let h = hour_ms.filter(|h| *h > 0.0)?;
    (order_ms > 0.0).then(|| ((h * POST_SPAN_HOURS / order_ms) as usize).max(POST_CAP_MIN))
}

impl Core {
    pub fn new(run: impl Into<String>, record: Option<PathBuf>) -> Self {
        Self {
            run: run.into(),
            builder: PictureBuilder::default(),
            lanes: Vec::new(),
            rules: rules(),
            ledger: Ledger::default(),
            mem: BTreeMap::new(),
            pending: Vec::new(),
            outcomes: BTreeMap::new(),
            last_hour: None,
            last_loop_ms: 0.0,
            record,
            speed: SpeedPolicy::default(),
            support: Support::default(),
            batch: None,
            beside: false,
            ui_queue: Vec::new(),
            judged_between: 0,
            faulted: Vec::new(),
            unanswered_total: 0,
            late_verdicts: 0,
            deferred_kept: 0,
            settled: BTreeMap::new(),
            post: None,
            answers: None,
            in_flight: BTreeMap::new(),
            carry: SendReport::default(),
            row_ended: None,
            same_hour: (0, 0.0),
            probes: (0, 0.0),
            lock_wait_ms: 0.0,
            last_speed_write_ms: 0.0,
            speed_unwritten: None,
            input_running: None,
            input_cost: BTreeMap::new(),
            input_route: BTreeMap::new(),
            input_yields: 0,
            input_over_ms: 0.0,
            input_long_noted: BTreeSet::new(),
            session: String::new(),
            clock_row: None,
            lane_cost: BTreeMap::new(),
            shed_hours: BTreeMap::new(),
            lane_due: BTreeMap::new(),
            decided: BTreeMap::new(),
            units_hosted: None,
            post_lag: BTreeMap::new(),
            refusals: Vec::new(),
            judge_records: Vec::new(),
            pause: PauseWatch::default(),
            pause_faults: Vec::new(),
            open_window: None,
            outbox: Vec::new(),
            decided_at: BTreeMap::new(),
            decided_kinds: BTreeMap::new(),
            lane_wait: BTreeMap::new(),
            order_ms: 0.0,
            last_speed: None,
            superseded: 0,
            stale_cut: 0,
            stale_prev: 0,
            asking: Vec::new(),
            unaccounted: 0,
            held_by_picture: BTreeMap::new(),
            unread_now: BTreeSet::new(),
            picture_cut: 0,
            post_cap: None,
            hours_a_row: 1.0,
            input_day: crate::input_day::InputDay::default(),
            row_counts: RowCounts::default(),
            last_rates: None,
            last_input: (0, 0.0),
            dated: BTreeMap::new(),
            dated_seq: 0,
            hold_recorded: None,
            backlog: crate::plan_run::BacklogRule::default(),
        }
    }

    /// One look at the pause (every picture and every clock probe, new hour or not): a pause of
    /// our own order is undone at once; someone else's is left alone (see [`PauseWatch`]).
    fn pause_look(
        &mut self,
        tools: &dyn Tools,
        plan: &Value,
        hour: GameHour,
        paused: bool,
        lease: &str,
    ) {
        let mut orders = take_left_paused();
        // a pause a clock write asked is the asker's: the orders around it did not make it
        let asked = if paused {
            crate::pause_guard::take_pause_asked()
        } else {
            None
        };
        if asked.is_some() {
            orders.clear();
        }
        self.pause.asked(asked);
        if paused && orders.is_empty() && self.pause.running_now() && self.pause.asked.is_none() {
            orders.extend(self.in_flight.values().map(|(o, _)| o.tool.clone()));
            orders.extend(self.input_running.iter().cloned());
        }
        let mut rows = Vec::new();
        // the unattended run's marker: the plan's speed.alone (no human in the game)
        let grace = (plan["speed"]["alone"] == json!(true)).then(|| {
            plan["speed"]["pause_grace_s"]
                .as_u64()
                .unwrap_or(SpeedPolicy::PAUSE_GRACE_S)
        });
        let window = self.open_window.clone();
        let not_ours = clock_ours(plan, &self.session).err();
        if let PauseAct::Unpause(n) = self.pause.look(
            hour,
            paused,
            &orders,
            window.as_deref(),
            grace,
            not_ours.as_deref(),
            Instant::now(),
            &mut rows,
            &mut self.pause_faults,
        ) {
            let mut args = json!({"paused": false});
            args["request_id"] = json!(format!("{}:unpause:{hour}:{n}", self.run));
            args["lease_token"] = json!(lease);
            let t = Instant::now();
            let verdict = match write_clock(tools, &args) {
                Ok(a) => {
                    json!({"ok": clock_read_back(&a, None), "read_back": clock_of_answer(&a), "route": a["route"].clone(),
                    "ms": t.elapsed().as_secs_f64() * 1000.0})
                }
                Err(e) => json!({"ok": false, "code": e.code, "message": e.message}),
            };
            rows.push(
                json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "unpause", "try": n,
                "chose": {"order": "hoi4_time", "args": args}, "verdict": verdict}),
            );
        }
        for r in &rows {
            eprintln!("[pause] {r}");
        }
        self.judge_records.extend(rows);
    }

    /// A clock intent the core may not write (the clock is not ours): one row for each new
    /// intent or reason, again a game day later while it stands.
    fn clock_intent_row(&mut self, hour: GameHour, intent: &Value, why: &str) -> Option<Value> {
        let key = format!("{intent}|{why}");
        if self
            .clock_row
            .as_ref()
            .is_some_and(|(k, h)| *k == key && hour - h < DAY)
        {
            return None;
        }
        self.clock_row = Some((key, hour));
        Some(
            json!({"v": 1, "hour": hour, "by": "core:speed", "kind": "clock_not_ours", "would_ask": intent,
            "intent_why": self.speed.last_reason, "why": why}),
        )
    }

    pub fn add_lane(&mut self, lane: Box<dyn Lane>) {
        self.lanes.push(lane);
    }

    pub fn has_lane(&self, name: &str) -> bool {
        self.lanes.iter().any(|l| l.name() == name)
    }

    fn sections(&self) -> BTreeSet<String> {
        let mut s: BTreeSet<String> = self
            .lanes
            .iter()
            .flat_map(|l| l.sections().iter().map(|x| x.to_string()))
            .collect();
        s.insert("clock".into());
        // the verdicts of batch orders come in this section, each delivered once: a picture
        // without it loses them (the live 1939 bed judged nothing)
        s.insert("orders".into());
        if self.guards().next().is_some() {
            s.insert("armies".into());
        }
        s
    }

    fn guards(&self) -> impl Iterator<Item = (String, GameHour)> + '_ {
        self.mem
            .iter()
            .filter_map(|(k, v)| Some((k.strip_prefix("intent:guard:")?.to_string(), v.as_i64()?)))
    }

    /// One turn of the hour signal: Ok(None) when the game hour has not moved since the last
    /// picture (nothing to decide), else the hour's report.
    pub fn hour(
        &mut self,
        tools: &dyn Tools,
        plan: &Value,
        lease: &str,
    ) -> Result<Option<HourReport>> {
        let began = Instant::now();
        // a cheap clock probe first: with nothing waiting for a verdict, a picture of the same
        // hour is not built (a live 1939 declaration bed: same-hour snapshots of 100-700 ms took most of the wall)
        if let Some(last) = self.last_hour {
            if self.in_flight.is_empty() && self.pending.is_empty() {
                if let Ok(t) = tools.call("hoi4_time", &json!({})) {
                    if t["date"]["raw"].as_i64() == Some(last) {
                        self.pause_look(tools, plan, last, clock_of(&t).1, lease);
                        self.probes.0 += 1;
                        self.probes.1 += began.elapsed().as_secs_f64() * 1000.0;
                        return Ok(None);
                    }
                }
            }
        }
        let mut pic = self.builder.build(tools, &self.sections(), &[])?;
        let taken = self.take_answers(pic.hour.max(self.last_hour.unwrap_or(0)));
        if pic.hour == 0 || self.last_hour == Some(pic.hour) {
            self.same_hour.0 += 1;
            self.same_hour.1 += began.elapsed().as_secs_f64() * 1000.0;
            self.carry.add(taken);
            // the server hands each verdict over once: a picture of the same hour still carries
            // them (a poll between hours took them and they were lost)
            let n = self.judge(&pic, false).0;
            self.judged_between += n;
            if pic.hour != 0 {
                self.session = pic.session.clone();
                self.open_window = open_window(&pic);
                self.pause_look(tools, plan, pic.hour, clock_speed(&pic).1, lease);
            }
            return Ok(None);
        }
        let mut rep = HourReport {
            hour: pic.hour,
            advanced: self.last_hour.map_or(1, |h| pic.hour.saturating_sub(h)),
            ..Default::default()
        };
        rep.hours_missed = (rep.advanced - 1).max(0);
        if self.last_hour.is_some() && !clock_speed(&pic).1 {
            self.hours_a_row = 0.7 * self.hours_a_row + 0.3 * rep.advanced.max(1) as f64;
        }
        let (speed, paused) = clock_speed(&pic);
        self.last_speed = speed;
        self.speed.observe(pic.hour, speed, paused, began);
        self.session = pic.session.clone();
        self.open_window = open_window(&pic);
        self.pause_look(tools, plan, pic.hour, paused, lease);
        rep.faults.append(&mut self.pause_faults);
        // extra reads: every lane's (and the guard's), each made once
        let mut extra: Vec<(String, Value)> = Vec::new();
        for l in &self.lanes {
            for e in l.extra_reads(&pic, &self.mem) {
                if !extra.contains(&e) {
                    extra.push(e);
                }
            }
        }
        let guarding = !self.has_lane("units");
        if guarding {
            for (tag, _) in self.guards() {
                let e = ("hoi4_front_plan".to_string(), json!({"enemy": [tag]}));
                if !extra.contains(&e) {
                    extra.push(e);
                }
            }
        }
        let snapshot_ms = began.elapsed().as_secs_f64() * 1000.0;
        let mut extra_ms = serde_json::Map::new();
        for (tool, args) in &extra {
            let key = crate::exec_core::extra_key(tool, args);
            let t = Instant::now();
            if let Ok(body) = tools.call(tool, args) {
                pic.extra.insert(key, std::sync::Arc::new(body));
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let e = extra_ms.entry(tool.clone()).or_insert(json!(0.0));
            *e = json!(e.as_f64().unwrap_or(0.0) + ms);
        }
        rep.picture_ms = began.elapsed().as_secs_f64() * 1000.0;
        // the old tick reads from it instead of the game (read-only for it)
        crate::exec_core::publish(&self.run, &pic);
        rep.picture_parts =
            json!({"snapshot": snapshot_ms, "server": pic.server_ms, "extra": extra_ms});
        let (judged, unanswered) = self.judge(&pic, true);
        rep.judged = judged + std::mem::take(&mut self.judged_between);
        rep.unanswered_total = self.unanswered_total;
        rep.late_verdicts = self.late_verdicts;
        rep.deferred_kept = self.deferred_kept;
        for (tool, id, since) in unanswered {
            // an order that went out and in two newer pictures had neither a verdict nor a sign in
            // the picture: nothing reached the game, or nothing reports it
            let key = format!("fault:order_unanswered:{tool}");
            self.mem
                .insert(key, json!({"order": id, "since": since, "hour": pic.hour}));
            rep.faults.push(format!("order_unanswered:{tool}:{id}"));
        }

        // decide
        // the waiting orders on this picture: a lane that lost one decides again in this hour
        let redecide = self.judge_waiting(&pic, plan);
        let t = Instant::now();
        let mut orders: Vec<Order> = Vec::new();
        let mut records: Vec<Value> = std::mem::take(&mut self.judge_records);
        // once a game day: the picture-to-post lag in game hours by kind
        if self.last_hour.is_some_and(|h| h / DAY != pic.hour / DAY) && !self.post_lag.is_empty() {
            let lag: BTreeMap<&str, BTreeMap<String, u32>> = std::mem::take(&mut self.post_lag)
                .into_iter()
                .map(|(k, m)| (k, m.into_iter().map(|(l, n)| (l.to_string(), n)).collect()))
                .collect();
            records.push(json!({"v": 1, "hour": pic.hour, "by": "core:post", "kind": "post_lag", "lag_hours_by_kind": lag,
                "tolerance_hours": POST_TOLERANCE.iter().map(|(k, t, _)| (k.to_string(), json!(t))).chain([("other".to_string(), json!(POST_TOLERANCE_OTHER.0))]).collect::<serde_json::Map<_, _>>()}));
        }
        let mem_view = self.mem.clone();
        // LOAD SHEDDING: the hour's work must fit before the next game hour comes (its wall ms at
        // the speed the game runs, measured); what does not is skipped lowest urgency first
        // (shed_plan), never paid for with a slower game. A skipped lane is due next hour.
        let mut loads = Vec::new();
        for (i, l) in self.lanes.iter().enumerate() {
            let name = l.name();
            let skipped = self.shed_hours.get(name).copied().unwrap_or(0);
            let due = l.due(&pic, &mem_view) || redecide.contains(name);
            if due {
                let e = self.lane_due.entry(name).or_insert((pic.hour, 0));
                *e = (pic.hour, pic.hour - e.0);
            }
            if due || skipped > 0 {
                let daily = self.lane_due.get(name).is_some_and(|(_, gap)| *gap >= DAY);
                loads.push(LaneLoad {
                    name,
                    index: i,
                    cost_ms: self.lane_cost.get(name).copied().unwrap_or(0.0),
                    skipped,
                    daily,
                });
            }
        }
        // (only while the game outruns the core: game hours went by unseen since the last picture;
        // a core that sees every hour has nothing to shed)
        let budget = if paused || rep.hours_missed == 0 {
            None
        } else {
            speed.and_then(|v| self.speed.hour_ms_at(v))
        };
        let spent = began.elapsed().as_secs_f64() * 1000.0;
        let (run, shed) = shed_plan(&loads, spent, budget);
        for &k in &shed {
            let ld = &loads[k];
            let h = self.shed_hours.entry(ld.name).or_insert(0);
            *h += rep.advanced.max(1);
            rep.shed.push(json!({"lane": ld.name, "skipped_hours": *h, "cost_ms": ld.cost_ms, "daily": ld.daily}));
        }
        if !shed.is_empty() {
            records.push(json!({"v": 1, "hour": pic.hour, "by": "core:shed", "kind": "shed", "lanes": rep.shed, "budget_ms": budget,
                "spent_ms": spent, "why": "the hour's work did not fit before the next game hour: the lowest-urgency lanes wait (each rises an hour's place a game hour skipped)"}));
        }
        let mut by_lane: Vec<Vec<Order>> = vec![Vec::new(); self.lanes.len()];
        for &k in &run {
            let i = loads[k].index;
            let l = &mut self.lanes[i];
            self.shed_hours.remove(l.name());
            let lane_t = Instant::now();
            let outcomes = self.outcomes.remove(l.name()).unwrap_or_default();
            let broken: Vec<Assumption> = Vec::new();
            let Decision {
                orders: o,
                writes,
                requests,
                records: lane_records,
            } = l.decide(&pic, &mem_view, plan, &outcomes, &broken);
            let lane_ms = lane_t.elapsed().as_secs_f64() * 1000.0;
            rep.lanes_ms.insert(l.name().to_string(), lane_ms);
            let c = self.lane_cost.entry(l.name()).or_insert(lane_ms);
            *c = 0.7 * *c + 0.3 * lane_ms;
            let unix_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            for mut r in lane_records {
                if let Some(m) = r.as_object_mut() {
                    m.insert("v".into(), json!(1));
                    m.insert("hour".into(), json!(pic.hour));
                    m.insert("picture".into(), json!(pic.generation));
                    m.insert("unix_ms".into(), json!(unix_ms));
                    m.entry("by")
                        .or_insert_with(|| json!(format!("lane:{}", l.name())));
                }
                records.push(r);
            }
            rep.lanes_run.push(l.name());
            by_lane[i].extend(o);
            for w in writes {
                self.mem.insert(w.key, w.value);
            }
            for r in requests {
                let key = format!("request:{}", r.key);
                if let std::collections::btree_map::Entry::Vacant(slot) = self.mem.entry(key) {
                    records.push(record(
                        &pic,
                        &format!("lane:{}", r.default.lane),
                        "ask",
                        Some(&r.default),
                        &format!("asks {} by hour {}", r.answerer, r.deadline),
                        None,
                    ));
                    slot.insert(
                        json!({"deadline": r.deadline, "answerer": r.answerer,
                            "default": {"lane": r.default.lane, "id": r.default.id, "tool": r.default.tool,
                                "args": r.default.args, "objects": r.default.objects, "cause": r.default.cause}}),
                    );
                }
            }
        }
        // gathered in registration order whatever order they ran in (ties and the batch's
        // first-come pools keep their order)
        orders.extend(by_lane.into_iter().flatten());
        orders.extend(self.due_defaults(&pic));
        if guarding {
            let (o, faults) = self.guard_orders(&pic);
            orders.extend(o);
            rep.faults.extend(faults);
        }
        rep.decide_ms = t.elapsed().as_secs_f64() * 1000.0;

        // the ownership gate first: an order whose family another owns never takes an object
        // (the units are hosted when this core runs its units lane, or the server says so: the
        // core hosted, or a plan-run call beside it)
        let units_hosted = self.units_hosted.unwrap_or_else(|| {
            self.has_lane(crate::exec_units::control::LANE)
                || CORE_HOSTED.load(std::sync::atomic::Ordering::Relaxed)
                || crate::plan_run::run_in_flight()
        });
        let (orders, violations) =
            ownership_gate(orders, crate::ownership::Facts::of(plan, units_hosted));
        // one order per object, every invariant
        let (orders, deferred) = resolve_objects(orders);
        let (orders, mut refused) = check_all(orders, &pic, &self.ledger, &self.rules);
        for (o, row) in violations {
            let mut r = record(
                &pic,
                &format!("lane:{}", o.lane),
                "ownership_violation",
                Some(&o),
                &format!(
                    "{} is owned by {}; {} may not send it",
                    o.tool,
                    row["owner"].as_str().unwrap_or(""),
                    row["producer"].as_str().unwrap_or("")
                ),
                None,
            );
            if let (Some(m), Some(extra)) = (r.as_object_mut(), row.as_object()) {
                m.extend(extra.clone());
            }
            records.push(r);
            refused.push((
                o,
                format!(
                    "ownership_violation: owned by {}",
                    row["owner"].as_str().unwrap_or("")
                ),
            ));
        }
        // the running budget of the batch: the game checks every order against the pools as
        // they stood before the batch, so the core keeps the sum
        let (orders, over) = crate::exec_rules::fit_batch(orders, &pic);
        refused.extend(over);
        for (o, why) in &deferred {
            records.push(record(
                &pic,
                &format!("lane:{}", o.lane),
                "hold",
                Some(o),
                why,
                None,
            ));
            self.outcome(o, pic.hour, Result_::Deferred(why.clone()));
        }
        for (o, why) in &refused {
            let (name, rest) = why.split_once(": ").unwrap_or((why, ""));
            let sub = rest.split_once("; first: ").map(|x| x.1.to_string());
            records.push(record(
                &pic,
                &format!("rule:{name}"),
                "refuse",
                Some(o),
                rest,
                Some(json!({"name": name, "substitute": sub})),
            ));
            // a rule's refusal goes back to the lane, not into the ledger: only the game's
            // answers hold an order by its cause (a held order would otherwise hold itself)
            let out = Outcome {
                id: o.id.clone(),
                lane: o.lane,
                tool: o.tool.clone(),
                hour: pic.hour,
                result: Result_::Refused(name.to_string()),
            };
            self.outcomes.entry(o.lane).or_default().push(out);
        }
        rep.deferred = deferred.len();
        rep.refused = refused.len();
        // the orders asked again (past their kind's tolerance) end by what their lanes decided now
        if !self.asking.is_empty() {
            let held: Vec<&Order> = deferred
                .iter()
                .chain(refused.iter())
                .map(|(o, _)| o)
                .collect();
            self.settle_asked(&rep.lanes_run, &orders, &held, &mut records, pic.hour);
        }

        // THE CLOCK (one writer, SpeedPolicy::want): the speed held (the plan's top unless the
        // core's own measurements show it does not keep up: SpeedPolicy::keep_up), written only
        // when the clock is ours (clock_ours); otherwise every intent is a row. Waiting work alone
        // never lowers it; what does not fit an hour is shed by priority in the decide step above.
        let waiting =
            self.in_flight.len() + self.pending.len() + deferred.len() + self.outbox.len();
        self.note_dated(pic.hour);
        // THE CORE'S OWN WORK PER GAME HOUR, smoothed: the last hour's row less its clock write,
        // plus the probes since. Never the wall between rows (at a slow speed that is the game's
        // own hour) and never the same-hour pictures: they are looks taken only because the hour
        // has not turned yet, more of them the slower the game runs, none at a faster speed (a
        // live France bed at speed 1: 0.1-0.8 s of them an hour held the predicted next speed
        // over its limit, and the speed stayed down with the core idle)
        if self.last_hour.is_some() {
            let c = (self.last_loop_ms - self.last_speed_write_ms).max(0.0) + self.probes.1;
            self.speed.cycle(c);
        }
        self.last_speed_write_ms = 0.0;
        if let Some(h) = self.last_hour {
            self.speed.count(speed, paused, pic.hour - h);
        }
        // the plan's ceiling (speed.max, the game's 1..5; a test bed's or a host's wish): the
        // writer never asks above it
        self.speed.max = plan["speed"]["max"]
            .as_u64()
            .map_or(4, |m| (m.clamp(1, 5) - 1) as u8);
        rep.tick_wait = tick_wait(
            self.mem.get(crate::tick_cadence::WAITING_ROW),
            pic.hour,
            crate::tick_cadence::other_than_tick(),
        );
        let clock = clock_ours(plan, &pic.session);
        // the speed held comes from the core's own measurements (when the clock is ours it is
        // written; when not, the intent is a row and the shedding serves the hour)
        let k = KeepUp {
            cycle_ms: self.speed.cycle_ms,
            advanced: rep.advanced,
            hours_a_row: self.hours_a_row,
            hours_allowed: hours_allowed(&self.decided_kinds, pic.hour),
            queue_age: self
                .outbox
                .iter()
                .map(|(_, d)| pic.hour - d)
                .max()
                .unwrap_or(0),
            queue_tolerance: self
                .outbox
                .iter()
                .map(|(o, _)| post_tolerance(&o.tool).1)
                .min()
                .unwrap_or(DAY),
            stale_cut: self.stale_prev,
            post_age: self
                .in_flight
                .values()
                .map(|(_, h)| pic.hour - h)
                .max()
                .unwrap_or(0),
        };
        // THE BACKLOG RULE (plan speed.rule "backlog", or the session's setting with a plan that
        // names no rule): the speed rises while necessary orders get through and the picture keeps
        // up, falls only on measured trouble, never pauses (crate::plan_speed). Its inputs are the
        // outbox numbers (backlog_of); the writer below asks for the speed it holds. Off: keep_up.
        let rule = crate::plan_run::backlog_source(plan);
        if let Some(source) = rule {
            if let Some(a) = self.backlog.authority_once(plan) {
                records.push(json!({"v": 1, "hour": pic.hour, "by": "core:speed", "kind": "speed_authority", "choice": a}));
            }
            let b = self.backlog_of(&pic, speed, paused, &k);
            // an unread war section counts against speed: the war ceiling
            let (ceiling, conflict) =
                crate::plan_run::backlog_ceiling(plan, b.at_war.unwrap_or(true));
            // the plan's key keeps the plan's top as a cap; the session's setting carries the
            // owner's range over it (the writer never asks above `max`)
            let ceiling = rule_ceiling(source, ceiling, self.speed.max);
            self.speed.max = ceiling.max(1) - 1;
            if let Some(mut row) = self.backlog.judge(&b, ceiling, clock.is_ok()) {
                row["plan_conflict"] = json!(conflict);
                row["clock"] = json!(if clock.is_ok() { "ours" } else { "not_ours" });
                records.push(json!({"v": 1, "hour": pic.hour, "by": "core:speed", "kind": "speed_choice", "choice": row.clone()}));
                rep.speed_choice = Some(row);
            }
            // THE RULE'S KEEP, in the record: its `speed_hold` row (the rule writes one a game
            // day at most) goes in once, when its hour is new
            if let Some(row) = self.backlog.last_hold_row.as_ref() {
                let at = row["hour"].as_i64();
                if at.is_some() && at != self.hold_recorded {
                    self.hold_recorded = at;
                    records.push(json!({"v": 1, "hour": pic.hour, "by": "core:speed", "kind": "speed_hold", "choice": row}));
                }
            }
            self.speed.held = self.backlog.held.map(|s| s.max(1) - 1);
        } else if let Some(mut row) = self.speed.keep_up(pic.hour, speed, paused, &k) {
            row["clock"] = json!(if clock.is_ok() { "ours" } else { "not_ours" });
            records.push(json!({"v": 1, "hour": pic.hour, "by": "core:speed", "kind": "speed_choice", "choice": row.clone()}));
            rep.speed_choice = Some(row);
        }
        rep.speed_held = self.speed.held;
        let wanted = self.speed.want(pic.hour, speed, paused);
        if let (Some(_), Some(w)) = (rule, &wanted) {
            self.speed.last_reason = format!(
                "the backlog rule's speed {} ({})",
                w["speed"].as_u64().map_or(0, |v| v + 1),
                rep.speed_choice
                    .as_ref()
                    .and_then(|r| r["why"].as_str())
                    .unwrap_or(self.backlog.last_hold.as_str())
            );
        }
        // a write not read back is asked again every hour until the game shows it
        let retry = self
            .speed_unwritten
            .as_ref()
            .map(|(a, _)| a.clone())
            .filter(|a| {
                clock.is_ok()
                    && !paused
                    && a["speed"]
                        .as_u64()
                        .is_some_and(|w| speed.map(u64::from) != Some(w))
            });
        if wanted.is_none() && retry.is_none() {
            self.speed_unwritten = None;
        }
        rep.speed_term = Some(
            if clock.is_ok() {
                "top"
            } else {
                "clock_not_ours"
            }
            .to_string(),
        );
        if let (Err(why), Some(w)) = (&clock, &wanted) {
            self.speed_unwritten = None;
            if let Some(r) = self.clock_intent_row(pic.hour, w, why) {
                records.push(r);
            }
        } else if let Some(target) = wanted.or(retry) {
            let want = target["speed"].as_u64().map(|v| v as u8);
            // the clock is written now, by the core itself, under the run's lease like every other
            // core order, and read back from the tool's receipt
            let args = speed_args(&target, &self.run, pic.hour, lease);
            let t = Instant::now();
            // the module's speed post (tens of ms); never in the input lane: the clock write is
            // no click, and the keys' fallback is serialised by the server's own controller
            // (input_busy: waited for within the hour by write_clock, else asked next hour)
            let answer = write_clock(tools, &args);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            self.last_speed_write_ms = ms;
            let verdict = match &answer {
                Ok(a) => {
                    json!({"ok": clock_read_back(a, want), "read_back": clock_of_answer(a), "route": a["route"].clone(), "ms": ms})
                }
                Err(e) => json!({"ok": false, "code": e.code, "message": e.message, "ms": ms}),
            };
            if verdict["ok"] == json!(true) {
                self.speed_unwritten = None;
            } else {
                // not taken: asked again at the next hour, and every hour until read back
                self.speed.forget_ask();
                let n = self.speed_unwritten.as_ref().map_or(0, |(_, n)| *n) + 1;
                self.speed_unwritten = Some((target.clone(), n));
                rep.faults.push(format!(
                    "speed_unwritten:{}:{}x:{}",
                    target,
                    n,
                    verdict["code"].as_str().unwrap_or("not_read_back")
                ));
            }
            records.push(json!({"v": 1, "hour": pic.hour, "by": "core:speed", "kind": "speed", "chose": {"order": "hoi4_time", "args": args},
                "why": self.speed.last_reason, "verdict": verdict, "cycle_ms": self.speed.cycle_ms,
                "game_hour_ms": want.and_then(|w| self.speed.hour_ms_at(w))}));
            rep.speed_order = want.or(Some(0));
            rep.speed_reason = Some(self.speed.last_reason.clone());
            rep.speed_verdict = Some(verdict);
        }
        rep.speed = speed;
        if waiting > 0 {
            rep.missed_with_work = rep.hours_missed;
        }
        rep.speed_hours = self.speed.hours_at.clone();
        for o in &orders {
            let why = if o.lane == "core" && o.id == "speed" {
                self.speed.last_reason.clone()
            } else {
                o.cause.clone()
            };
            records.push(record(
                &pic,
                &format!("lane:{}", o.lane),
                "choose",
                Some(o),
                &why,
                None,
            ));
        }
        let rt = Instant::now();
        self.write_records(&records);
        rep.records_ms = rt.elapsed().as_secs_f64() * 1000.0;

        // one batch out
        let t = Instant::now();
        let mut s = std::mem::take(&mut self.carry);
        s.add(taken);
        if !orders.is_empty() || !self.outbox.is_empty() {
            s.add(self.send(tools, lease, pic.hour, orders)?);
        }
        {
            rep.posted = s.posted;
            rep.answers = s.answers;
            rep.answered_orders = s.answered_orders;
            rep.post_ms_max = s.ms_max;
            rep.sent = s.receipts;
            rep.settled_at_send = s.settled;
            // the row's refusals: the core's rules' and the game's at the post
            rep.refused += s.refused;
            rep.alone = s.alone;
            rep.queued = s.queued;
            rep.unreceipted = s.missing.len();
            for (tool, id) in s.missing {
                self.mem.insert(
                    format!("fault:no_receipt:{tool}"),
                    json!({"order": id, "hour": pic.hour}),
                );
                rep.faults.push(format!("no_receipt:{tool}:{id}"));
            }
        }
        rep.send_ms = t.elapsed().as_secs_f64() * 1000.0;
        rep.refusals = self.take_refusals();
        rep.in_flight = self.in_flight.len();
        rep.outbox = self.outbox.len();
        rep.outbox_wait_max = self
            .outbox
            .iter()
            .map(|(_, d)| pic.hour - d)
            .max()
            .unwrap_or(0);
        rep.superseded = std::mem::take(&mut self.superseded);
        rep.stale_cut = std::mem::take(&mut self.stale_cut);
        rep.unaccounted = std::mem::take(&mut self.unaccounted);
        rep.picture_cut = std::mem::take(&mut self.picture_cut);
        self.stale_prev = rep.stale_cut;
        rep.post_cap = self.post_cap;
        rep.input_queue = self.ui_queue.len();
        rep.input_yields = std::mem::take(&mut self.input_yields);
        rep.input_over_ms = std::mem::take(&mut self.input_over_ms);
        self.last_input = (rep.input_yields, rep.input_over_ms);
        // THE OUTBOX NUMBERS of this row: what got through per game hour it covered
        self.row_counts.sent += rep.posted;
        let per = rep.advanced.max(1) as f64;
        let c = std::mem::take(&mut self.row_counts);
        let rates = (
            c.decided as f64 / per,
            c.sent as f64 / per,
            c.verified as f64 / per,
        );
        rep.outbox_stats = self.outbox_stats(&pic, Some(rates));
        self.last_rates = Some(rates);
        self.input_day_row(pic.hour);
        self.last_hour = Some(pic.hour);
        rep.total_ms = began.elapsed().as_secs_f64() * 1000.0;
        rep.between = json!({
            "since_last_row_ms": self.row_ended.map(|t| began.duration_since(t).as_secs_f64() * 1000.0),
            "same_hour_pictures": self.same_hour.0, "same_hour_ms": self.same_hour.1,
            "probes": self.probes.0, "probes_ms": self.probes.1, "lock_wait_ms": self.lock_wait_ms,
        });
        self.same_hour = (0, 0.0);
        self.probes = (0, 0.0);
        self.lock_wait_ms = 0.0;
        self.row_ended = Some(Instant::now());
        self.last_loop_ms = rep.total_ms;
        Ok(Some(rep))
    }

    /// THE OUTBOX NUMBERS now ([`OutboxStats`]): the waiting orders (outbox and input queue) by
    /// class and kind with their oldest waits, the poster's hand, and `rates` (decided, sent,
    /// verified per game hour of a row: the last finished row's for the speed rule, this row's
    /// at the hour's end).
    pub fn outbox_stats(&self, pic: &Picture, rates: Option<(f64, f64, f64)>) -> OutboxStats {
        let hour = pic.hour;
        let mut st = OutboxStats {
            picture_age_h: self.hours_a_row,
            in_flight: self.in_flight.len(),
            ..Default::default()
        };
        for (o, d) in self.outbox.iter().chain(self.ui_queue.iter()) {
            let age = (hour - d).max(0);
            let class = urgency_class(o);
            let (kind, tol, _) = order_tolerance(o);
            st.pending_by_class[class] += 1;
            *st.pending_by_kind.entry(kind).or_default() += 1;
            if st.oldest_pending_kind.is_none() || age > st.oldest_pending_h {
                st.oldest_pending_h = age;
                st.oldest_pending_kind = Some(o.tool.clone());
            }
            if class < 2 {
                if st.oldest_necessary_kind.is_none() || age > st.oldest_necessary_h {
                    st.oldest_necessary_h = age;
                    st.oldest_necessary_kind = Some(o.tool.clone());
                }
                st.necessary_tolerance_h =
                    Some(st.necessary_tolerance_h.map_or(tol, |t| t.min(tol)));
            }
        }
        if let Some((o, h)) = self
            .in_flight
            .values()
            .max_by_key(|(_, h)| (hour - h).max(0))
        {
            st.oldest_in_flight_h = (hour - h).max(0);
            st.oldest_in_flight_kind = Some(o.tool.clone());
        }
        st.dated_late = self.dated.values().cloned().collect();
        st.at_war_with = pic
            .get("wars")
            .and_then(|w| w["wars"]["enemies"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect()
            });
        (st.input_yields, st.input_over_ms) = self.last_input;
        if let Some((d, s, v)) = rates {
            st.decided_per_h = Some(d);
            st.sent_per_h = Some(s);
            st.verified_per_h = Some(v);
        }
        st
    }

    /// THE BACKLOG for the speed rule ([`crate::plan_run::Backlog`]), from the outbox numbers and
    /// the picture: at war from the wars section (unread: UNKNOWN); fighting = at war and an
    /// order of a kind that moves units by the hour (urgency class 0) decided within a game day;
    /// the oldest necessary order is the older of the oldest waiting and the post in hand.
    fn backlog_of(
        &self,
        pic: &Picture,
        speed: Option<u8>,
        paused: bool,
        k: &KeepUp,
    ) -> crate::plan_run::Backlog {
        let st = self.outbox_stats(pic, self.last_rates);
        let at_war = pic.get("wars").and_then(|w| w["wars"]["at_war"].as_bool());
        let moving = self.decided_kinds.iter().any(|(kind, at)| {
            pic.hour - at < DAY && POST_TOLERANCE.iter().any(|(k, t, _)| k == kind && *t < DAY)
        });
        let decided_tol = self
            .decided_kinds
            .iter()
            .filter(|(_, at)| pic.hour - **at < DAY)
            .map(|(kind, _)| {
                POST_TOLERANCE
                    .iter()
                    .find(|(k, _, _)| k == kind)
                    .map_or(POST_TOLERANCE_OTHER.0, |(_, t, _)| *t)
            })
            .min();
        crate::plan_run::Backlog {
            hour: pic.hour,
            speed: speed.map(|s| s + 1),
            paused,
            at_war,
            fighting: at_war.map(|w| w && moving),
            oldest_necessary_h: Some(st.oldest_necessary_h.max(st.oldest_in_flight_h)),
            tolerance_h: Some(
                st.necessary_tolerance_h
                    .or(decided_tol)
                    .unwrap_or(POST_TOLERANCE_OTHER.0),
            ),
            picture_age_h: Some(st.picture_age_h),
            cycle_h: Some(k.hours_allowed),
            pending: st.pending_by_class,
            verified_per_h: st.verified_per_h,
            decided_per_h: st.decided_per_h,
            stale_necessary: k.stale_cut,
            hour_ms: speed.and_then(|s| self.speed.hour_ms_at(s)),
            read_ms_per_h: None,
        }
    }

    /// THE PLAN'S LATE DATED ROWS from the planner's `[dated]` rows on the feed (plan_run
    /// `dated_row`): a row is offered or named as held only while it is past its planned day and
    /// not done, at least once a game day while so; the newest per lane:row is kept, and a row not
    /// named within the last game day (done, or no longer due) leaves. A feed that
    /// dropped rows (`missed`) keeps what was read.
    fn note_dated(&mut self, now: GameHour) {
        let v = crate::watch::feed().observe(
            self.dated_seq,
            &["dated_turn".to_string()],
            false,
            usize::MAX,
        );
        if let Some(seq) = v["seq"].as_u64() {
            self.dated_seq = seq;
        }
        for c in v["changes"].as_array().into_iter().flatten() {
            let d = &c["detail"];
            let key = format!(
                "{}:{}",
                d["lane"].as_str().unwrap_or(""),
                d["row"].as_str().unwrap_or("")
            );
            self.dated.insert(key, d.clone());
        }
        self.dated.retain(|_, d| {
            d["hour"]
                .as_i64()
                .is_some_and(|h| (0..=DAY).contains(&(now - h)))
        });
    }

    /// At a new game day: the input's row of the day before, to stderr and the record.
    fn input_day_row(&mut self, hour: GameHour) {
        let held = crate::controller_queue::HELD_MS.load(std::sync::atomic::Ordering::Relaxed);
        let dropped = crate::exec_units::control::DROPPED_UNCHANGED
            .load(std::sync::atomic::Ordering::Relaxed);
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let hour_ms = self.last_speed.and_then(|v| self.speed.hour_ms_at(v));
        if let Some(mut row) = self.input_day.roll(hour, held, dropped, wall, hour_ms) {
            row["v"] = json!(1);
            row["by"] = json!("core:input");
            eprintln!("[input_day] {row}");
            self.write_records(&[row]);
        }
    }

    fn outcome(&mut self, o: &Order, hour: GameHour, result: Result_) {
        let out = Outcome {
            id: o.id.clone(),
            lane: o.lane,
            tool: o.tool.clone(),
            hour,
            result,
        };
        if matches!(out.result, Result_::Applied) {
            self.row_counts.verified += 1;
        }
        if unaccounted_end(&out.result) {
            self.unaccounted += 1;
        }
        // pending is recorded too: an order is never re-sent while the game has not shown it
        if !matches!(out.result, Result_::Deferred(_)) {
            self.ledger.record(o, &out);
        }
        self.outcomes.entry(o.lane).or_default().push(out);
    }

    /// Judges the pending orders from the picture: first the order tool's own verdicts (the
    /// snapshot's `orders` section: applied, refused, diverged, never_ran), then the order's
    /// expected effect, then `never_seen` after [`UNSEEN_PICTURES`] newer pictures. Returns how
    /// many got a terminal outcome, and the orders that ended with neither a verdict nor a sign.
    fn judge(&mut self, pic: &Picture, new_hour: bool) -> (usize, Vec<(String, String, GameHour)>) {
        let verdicts: BTreeMap<String, Value> = pic
            .get("orders")
            .map(|b| b["verdicts"].as_array().cloned().unwrap_or_default())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| Some((v["id"].as_str()?.to_string(), v)))
            .collect();
        // the bridge's orders whose look was skipped for a held input controller: in progress, their verdict follows
        let deferred: Vec<String> = pic
            .get("orders")
            .and_then(|b| b["deferred_looks"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|d| d["request_id"].as_str().map(str::to_string))
            .collect();
        let listed = |id: &str| {
            let w = wire_id(id);
            deferred.iter().any(|r| {
                r == id
                    || r == &w
                    || r.ends_with(&format!(":{id}"))
                    || r.ends_with(&format!(":{w}"))
            })
        };
        let mut keep = Vec::new();
        let mut n = 0;
        let mut unanswered = Vec::new();
        // a verdict for an order already closed as never_seen: applied to its lane now, once, and its fault closed
        if !self.faulted.is_empty() {
            for o in std::mem::take(&mut self.faulted) {
                let Some(v) = verdicts
                    .get(&o.id)
                    .or_else(|| verdicts.get(&wire_id(&o.id)))
                else {
                    self.faulted.push(o);
                    continue;
                };
                let Some(r) = verdict(v) else {
                    self.faulted.push(o);
                    continue;
                };
                let mut rec = record(
                    pic,
                    &format!("lane:{}", o.lane),
                    "verdict",
                    Some(&o),
                    &format!(
                        "{} after the order was closed unanswered",
                        v["result"].as_str().unwrap_or("")
                    ),
                    None,
                );
                rec["verdict"] = json!({"result": v["result"], "code": v["code"], "tool": o.tool, "at_send": false, "late": true});
                self.judge_records.push(rec);
                let key = format!("fault:order_unanswered:{}", o.tool);
                if self
                    .mem
                    .get(&key)
                    .is_some_and(|f| f["order"] == json!(o.id))
                {
                    self.mem.remove(&key);
                }
                self.outcome(&o, pic.hour, r);
                self.late_verdicts += 1;
                n += 1;
            }
        }
        // results final at the send, handed over once in the orders section: judged now (the
        // outcome was taken at the send; the verdict is counted and recorded)
        for (id, v) in &verdicts {
            if v["at_send"] != json!(true) {
                continue;
            }
            if let Some((o, r, _)) = self.settled.remove(id) {
                n += 1;
                let verdict = v["result"].as_str().unwrap_or("").to_string();
                let mut rec = record(
                    pic,
                    &format!("lane:{}", o.lane),
                    "verdict",
                    Some(&o),
                    &format!(
                        "{verdict} at the send{}",
                        v["code"]
                            .as_str()
                            .map(|c| format!(" ({c})"))
                            .unwrap_or_default()
                    ),
                    None,
                );
                rec["verdict"] = json!({"result": verdict, "code": v["code"], "tool": o.tool, "at_send": true,
                    "outcome": format!("{r:?}")});
                self.judge_records.push(rec);
            }
        }
        for mut s in std::mem::take(&mut self.pending) {
            if !new_hour {
                // between hours only the verdicts count (no picture of a new hour was seen)
                if let Some(r) = verdicts
                    .get(&s.order.id)
                    .or_else(|| verdicts.get(&wire_id(&s.order.id)))
                    .and_then(verdict)
                {
                    self.outcome(&s.order, pic.hour, r);
                    n += 1;
                } else {
                    keep.push(s);
                }
                continue;
            }
            s.pictures += 1;
            if let Some(v) = verdicts
                .get(&s.order.id)
                .or_else(|| verdicts.get(&wire_id(&s.order.id)))
            {
                let code = v["code"].as_str().unwrap_or("").to_string();
                let r = match v["result"].as_str() {
                    Some("applied") => Some(Result_::Applied),
                    Some("refused") => Some(Result_::Refused(code)),
                    Some("diverged") => Some(Result_::Diverged(code)),
                    Some("never_ran") => Some(Result_::Diverged("never_ran".into())),
                    _ => None,
                };
                if let Some(r) = r {
                    let mut rec = record(
                        pic,
                        &format!("lane:{}", s.order.lane),
                        "verdict",
                        Some(&s.order),
                        &format!("{} on a newer picture", v["result"].as_str().unwrap_or("")),
                        None,
                    );
                    rec["verdict"] = json!({"result": v["result"], "code": v["code"], "tool": s.order.tool, "at_send": false});
                    self.judge_records.push(rec);
                    self.outcome(&s.order, pic.hour, r);
                    n += 1;
                    continue;
                }
            }
            let seen = s.order.expect.as_ref().and_then(|e| e.holds(pic));
            match seen {
                Some(true) => {
                    self.outcome(&s.order, pic.hour, Result_::Applied);
                    n += 1;
                }
                _ if s.pictures >= UNSEEN_PICTURES
                    && s.batched
                    && s.pictures < DEFERRED_PICTURES
                    && listed(&s.order.id) =>
                {
                    self.deferred_kept += 1;
                    keep.push(s);
                }
                _ if s.pictures >= UNSEEN_PICTURES => {
                    if s.batched || s.order.expect.is_some() {
                        unanswered.push((s.order.tool.clone(), s.order.id.clone(), s.hour));
                        self.unanswered_total += 1;
                    }
                    if s.batched {
                        self.faulted.push(s.order.clone());
                        let n = self.faulted.len();
                        if n > 256 {
                            self.faulted.drain(..n - 256);
                        }
                    }
                    self.outcome(
                        &s.order,
                        pic.hour,
                        Result_::Diverged(format!("never_seen since {}", s.hour)),
                    );
                    n += 1;
                }
                _ => keep.push(s),
            }
        }
        self.pending = keep;
        (n, unanswered)
    }

    /// The default orders of requests whose deadline passed unanswered (an answer is the memory
    /// row `answer:<key>`).
    fn due_defaults(&mut self, pic: &Picture) -> Vec<Order> {
        let due: Vec<String> = self
            .mem
            .iter()
            .filter_map(|(k, v)| {
                let key = k.strip_prefix("request:")?;
                let d = v["deadline"].as_i64()?;
                (pic.hour >= d && !self.mem.contains_key(&format!("answer:{key}")))
                    .then(|| key.to_string())
            })
            .collect();
        let mut out = Vec::new();
        for key in due {
            let Some(v) = self.mem.remove(&format!("request:{key}")) else {
                continue;
            };
            let d = &v["default"];
            let lane = self
                .lanes
                .iter()
                .map(|l| l.name())
                .find(|n| Some(*n) == d["lane"].as_str())
                .unwrap_or("core");
            let mut o = Order::new(
                lane,
                d["id"].as_str().unwrap_or(&key),
                d["tool"].as_str().unwrap_or(""),
                d["args"].clone(),
            );
            o.objects = d["objects"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            o.cause = format!("default:{key}");
            out.push(o);
        }
        out
    }

    /// The stop-gap answer to `intent:guard:<TAG>` until the units lane owns it: the armies the
    /// front plan assigns to a hold front that is short front the border (its own
    /// `hoi4_army_front` calls); armies an operation or the units layer holds
    /// (`intent:army:<name>` in memory) are left alone. A guard older than [`guard_limit`] is a
    /// fault row `guard_unanswered:<TAG>`.
    fn guard_orders(&mut self, pic: &Picture) -> (Vec<Order>, Vec<String>) {
        let mut orders = Vec::new();
        let mut faults = Vec::new();
        let guards: Vec<(String, GameHour)> = self.guards().collect();
        for (tag, since) in guards {
            let Some(fp) = pic.extra("hoi4_front_plan", &json!({"enemy": [tag.clone()]})) else {
                continue;
            };
            let mut short = 0u64;
            let mut hops: Option<u64> = None;
            for f in fp["fronts"].as_array().into_iter().flatten() {
                if f["role"] != "hold" {
                    continue;
                }
                let missing = f["divisions"]["missing"].as_u64().unwrap_or(0);
                short += missing;
                if missing == 0 {
                    continue;
                }
                for a in f["armies_here"].as_array().into_iter().flatten() {
                    if let Some(h) = a["hops_to_border"].as_u64() {
                        hops = Some(hops.map_or(h, |x| x.max(h)));
                    }
                }
                for c in f["suggested_calls"].as_array().into_iter().flatten() {
                    if c["tool"] != "hoi4_army_front" {
                        continue;
                    }
                    let Some(army) = c["args"]["army"].as_str() else {
                        continue;
                    };
                    if self.mem.contains_key(&format!("intent:army:{army}")) {
                        continue;
                    }
                    // (the stop-gap stands in for the units lane: its orders are that lane's family)
                    let mut o = Order::new(
                        crate::exec_units::control::LANE,
                        format!("guard:{tag}:{army}"),
                        "hoi4_army_front",
                        c["args"].clone(),
                    );
                    o.objects = vec![format!("army:{army}")];
                    o.cause = format!(
                        "guard:{tag}:{}:{missing}",
                        f["front"].as_str().unwrap_or("")
                    );
                    o.facts = vec!["armies".into()];
                    // below any operation's order on the same army
                    o.value = 1.0;
                    orders.push(o);
                }
            }
            if short == 0 {
                self.mem.remove(&format!("intent:guard:{tag}"));
                continue;
            }
            let limit = guard_limit(hops);
            if pic.hour.saturating_sub(since) > limit {
                let key = format!("fault:guard_unanswered:{tag}");
                self.mem.entry(key).or_insert_with(
                    || json!({"since": since, "limit_hours": limit, "missing": short}),
                );
                faults.push(format!("guard_unanswered:{tag}"));
            }
        }
        (orders, faults)
    }

    /// One batch out; orders the batch has no in-process route for (`ui_route_only`) go alone
    /// through their own tool in the same hour. Every order needs a receipt: a result row or its
    /// tool's answer; one without is not counted as sent and is reported.
    fn send(
        &mut self,
        tools: &dyn Tools,
        lease: &str,
        hour: GameHour,
        orders: Vec<Order>,
    ) -> Result<SendReport> {
        let rid = format!("{}:{hour}", self.run);
        let mut rep = SendReport::default();
        self.row_counts.decided += orders.len();
        let mut orders = orders;
        if self.post.is_some() {
            // the poster runs one batch at a time: while it has one in hand, the hour's orders
            // wait in the outbox (replacing an older decision of their kind), never in its queue
            // (the waiting orders were judged on this hour's picture before the lanes decided:
            // judge_waiting; what was enqueued now was decided on it)
            self.enqueue(orders, hour);
            if !self.in_flight.is_empty() {
                return Ok(rep);
            }
            orders = self.take_outbox(hour);
        }
        if orders.is_empty() {
            return Ok(rep);
        }
        let alone: Vec<Order>;
        if self.batch != Some(false) {
            let list: Vec<Value> = orders
                .iter()
                .map(|o| json!({"id": wire_id(&o.id), "tool": o.tool, "args": o.args}))
                .collect();
            let args = json!({"orders": list, "lease_token": lease, "request_id": rid});
            if let Some(post) = &self.post {
                // the poster thread runs the batch; the hour does not wait on the tools' settle
                // reads (seconds each). Every order is pending until its receipt comes back.
                let ids: Vec<String> = orders.iter().map(|o| o.id.clone()).collect();
                if post
                    .send(PostBatch {
                        args: args.clone(),
                        ids,
                        hour,
                    })
                    .is_ok()
                {
                    rep.posted = orders.len();
                    for o in orders {
                        self.outcome(&o, hour, Result_::Pending);
                        self.in_flight.insert(o.id.clone(), (o, hour));
                    }
                    return Ok(rep);
                }
                self.post = None;
            }
            match tools.call("hoi4_orders", &args) {
                Ok(ans) => {
                    self.batch = Some(true);
                    alone = self.take_batch(orders, hour, &ans, &mut rep);
                }
                Err(e) if e.code == "unknown_tool" || e.code == "not_available" => {
                    self.batch = Some(false);
                    alone = orders;
                }
                Err(e) => return Err(e),
            }
        } else {
            alone = orders;
        }
        if self.beside {
            rep.queued = alone.len();
            self.decided
                .extend(alone.iter().map(|o| (o.id.clone(), hour)));
            self.ui_queue.extend(alone.into_iter().map(|o| (o, hour)));
            return Ok(rep);
        }
        let mut alone = alone;
        alone.sort_by_key(input_rank);
        for o in alone {
            let mut args = o.args.clone();
            if let Some(m) = args.as_object_mut() {
                m.insert("lease_token".into(), json!(lease));
                m.insert(
                    "request_id".into(),
                    json!(crate::exec_core::request_id(&format!("{rid}:{}", o.id))),
                );
            }
            let answer = call_waiting_route(tools, &o.tool, &args, input_rank(&o));
            let r = self.receipt_of(&o, answer);
            rep.receipts += 1;
            rep.alone += 1;
            if matches!(r["result"].as_str(), Some("refused") | Some("diverged")) {
                rep.refused += 1;
            }
            if !self.take_result(o, hour, &r, false) {
                rep.settled += 1;
            }
        }
        Ok(rep)
    }

    /// Orders into the outbox. A newer decision replaces a waiting order with the same id, or with
    /// the same EFFECT on the same objects ([`effect_key`]: an execute and a stop replace each
    /// other, a distribute, an arrow's removal or a drawing never replace an execute nor each
    /// other). The replacement keeps the old one's place and wait in the queue unless an order that
    /// must precede it on the same objects was queued after it ([`must_follow`]: draw before
    /// execute, delete before redraw: then the sequence stays and it goes behind; a distribute
    /// does not reorder it); its own decision hour is kept apart for
    /// the staleness cut. The replaced one ends Deferred "superseded".
    fn enqueue(&mut self, orders: Vec<Order>, hour: GameHour) {
        for o in orders {
            self.narrow_waiting(&o, hour);
            let key = effect_key(&o);
            let same = self.outbox.iter().position(|(q, _)| {
                q.id == o.id
                    || (!o.objects.is_empty() && q.objects == o.objects && effect_key(q) == key)
            });
            let mut place = None;
            let mut chain_end = None;
            if let Some(i) = same {
                let (old, decided) = self.outbox.remove(i);
                let behind = self.outbox[i..].iter().any(|(q, _)| {
                    must_follow(&o, q) && q.objects.iter().any(|x| o.objects.contains(x))
                });
                // THE DECISION ORDER IN A CHAIN ([`chains_of`]): an order of ANOTHER tool on its
                // army (or its divisions) decided after the replaced one and still waiting is older
                // than this decision: the replacement goes behind it, keeping its wait (a Polish
                // bed: Army 2's move decided again after the group of Armies 1 and 2 took the
                // move's place and reached the game before the group). One tool's own effects on
                // an army keep the order `must_follow` gives them (an execute replaces a stop in
                // its place ahead of a distribute)
                let ks = chains_of(&o);
                let chained = self.outbox[i..]
                    .iter()
                    .any(|(q, _)| q.tool != o.tool && chains_of(q).iter().any(|k| ks.contains(k)));
                if chained && !behind {
                    chain_end = Some(decided);
                } else if !behind {
                    place = Some((i, decided));
                }
                if old.id != o.id {
                    self.superseded += 1;
                    // a dropped order's row names its cause: the newer decision of its effect, how
                    // long it waited and what stood before it (the outbox, the batch in hand)
                    self.judge_records.push(json!({"v": 1, "hour": hour, "by": "core:post", "kind": "superseded_in_outbox", "lane": old.lane,
                        "id": old.id, "tool": old.tool, "effect": key, "by_id": o.id, "decided_hour": decided, "waited_hours": hour - decided,
                        "keeps_place": place.is_some(), "behind_its_chain": chain_end.is_some(), "share_wait_since": self.lane_wait.get(&share_of(&old)), "outbox": self.outbox.len(),
                        "in_flight": self.in_flight.len(),
                        "why": "a newer decision of the same effect on the same objects replaced it before the poster was free; it keeps its place and its share its wait"}));
                    self.ledger.release(&old);
                    self.outcome(
                        &old,
                        hour,
                        Result_::Deferred(format!("superseded by {}", o.id)),
                    );
                }
                self.decided_at.remove(&old.id);
            }
            self.lane_wait.entry(share_of(&o)).or_insert(hour);
            self.decided_kinds.insert(post_tolerance(&o.tool).0, hour);
            match (place, chain_end) {
                (Some((i, queued)), _) => {
                    self.decided_at.insert(o.id.clone(), hour);
                    self.outbox.insert(i, (o, queued));
                }
                (None, Some(queued)) => {
                    self.decided_at.insert(o.id.clone(), hour);
                    self.outbox.push((o, queued));
                }
                (None, None) => self.outbox.push((o, hour)),
            }
        }
    }

    /// A NEWER DECISION FOR SOME OF A WAITING MOVE'S (OR DETACH'S) DIVISIONS: the lane's current
    /// decision for those divisions differs from the waiting one (decided in an earlier hour), so
    /// they leave it. The waiting order keeps the rest of its divisions and its place; with none
    /// left it ends superseded. An old order never lands after the lane decided otherwise for the
    /// same divisions. One row per narrowed order (by_id, divisions taken and left).
    fn narrow_waiting(&mut self, o: &Order, hour: GameHour) {
        if !matches!(o.tool.as_str(), "hoi4_army_move" | "hoi4_army_detach") {
            return;
        }
        let divs = |x: &Order| -> BTreeSet<String> {
            x.args["divisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        };
        let mine = divs(o);
        if mine.is_empty() {
            return;
        }
        let mut ended = Vec::new();
        for in_queue in [false, true] {
            let list = if in_queue {
                std::mem::take(&mut self.ui_queue)
            } else {
                std::mem::take(&mut self.outbox)
            };
            let mut keep = Vec::with_capacity(list.len());
            for (mut q, queued) in list {
                let decided = if in_queue {
                    self.decided.get(&q.id)
                } else {
                    self.decided_at.get(&q.id)
                }
                .copied()
                .unwrap_or(queued);
                let theirs = divs(&q);
                let taken: Vec<String> = theirs.intersection(&mine).cloned().collect();
                if q.tool != o.tool
                    || q.id == o.id
                    || q.objects == o.objects
                    || decided >= hour
                    || taken.is_empty()
                {
                    keep.push((q, queued));
                    continue;
                }
                let left: Vec<String> = theirs.difference(&mine).cloned().collect();
                self.judge_records.push(json!({"v": 1, "hour": hour, "by": "core:post", "kind": "narrowed_in_outbox", "lane": q.lane, "id": q.id,
                    "tool": q.tool, "by_id": o.id, "divisions_taken": taken.len(), "divisions_left": left.len(), "decided_hour": decided,
                    "waited_hours": hour - decided, "input_queue": in_queue,
                    "why": "the lane decided again for some of its divisions: they follow the newer decision, the waiting order keeps the rest"}));
                self.ledger.release(&q);
                if left.is_empty() {
                    ended.push((q, in_queue));
                    continue;
                }
                q.args["divisions"] = json!(left);
                q.objects.retain(|x| {
                    !taken
                        .iter()
                        .any(|d| x.strip_prefix("division:") == Some(d.as_str()))
                });
                keep.push((q, queued));
            }
            if in_queue {
                self.ui_queue = keep;
            } else {
                self.outbox = keep;
            }
        }
        for (q, in_queue) in ended {
            self.superseded += 1;
            if in_queue {
                self.decided.remove(&q.id);
            } else {
                self.decided_at.remove(&q.id);
            }
            self.outcome(
                &q,
                hour,
                Result_::Deferred(format!("superseded by {}", o.id)),
            );
        }
    }

    /// Every hour, the poster free or not: outbox orders older than their kind's tolerance are
    /// taken aside and their lanes asked again on the current picture in this hour
    /// ([`Core::ask_again`], a row each); never dropped unasked. With supersession this bounds the
    /// outbox by the lanes' decisions within their kinds' tolerances.
    fn cut_outbox(&mut self, now: GameHour) -> BTreeSet<&'static str> {
        let (mut fresh, mut stale) = (Vec::new(), Vec::new());
        for (o, decided) in std::mem::take(&mut self.outbox) {
            let (kind, tolerance, _) = order_tolerance(&o);
            // a replacement keeps its queue place; its staleness counts from its own decision
            let own = self.decided_at.get(&o.id).copied().unwrap_or(decided);
            // an order the hour's picture judged holding is kept whatever its age
            if now - own > tolerance && !self.held_by_picture.contains_key(&o.id) {
                self.decided_at.remove(&o.id);
                let st = StaleOrder {
                    id: o.id.clone(),
                    tool: o.tool.clone(),
                    kind,
                    decided: own,
                    now,
                    tolerance,
                };
                stale.push((o, decided, fresh.len(), st));
            } else {
                fresh.push((o, decided));
            }
        }
        self.outbox = fresh;
        // the rows name what still stands before the poster
        for (o, queued, place, st) in stale {
            self.ask_again(o, queued, Some(place), st);
        }
        self.asking.iter().map(|a| a.order.lane).collect()
    }

    /// ASK THE LANE AGAIN: an order past its kind's tolerance is not dropped. It is taken aside
    /// (not posted while asked), its lane hears it (Deferred `stale_at_post:<decided>:<now>:asked`,
    /// its pending mark released) and decides again on the current picture in this hour (in the
    /// input route's case, at the next hour). [`Core::settle_asked`] ends it by what the lane did.
    /// (A live war bed: a group creation cut stale was Diverged, its lane read that as the game's
    /// refusal and never sent it again for the same cause: 16 days without a unit order. A war
    /// bed's records: 304 closing moves decided against 49 army moves sent, the rest cut unasked.)
    fn ask_again(&mut self, o: Order, queued: GameHour, place: Option<usize>, st: StaleOrder) {
        self.stale_cut += 1;
        let why = order_tolerance(&o).2;
        self.input_day
            .past_validity(o.lane, &o.tool, st.now - st.decided, st.tolerance);
        self.judge_records.push(json!({"v": 1, "hour": st.now, "by": "core:post", "kind": "asked_at_post", "lane": o.lane, "id": o.id,
            "tool": o.tool, "order_kind": st.kind, "decided_hour": st.decided, "post_hour": st.now, "tolerance_hours": st.tolerance,
            "share_wait_since": self.lane_wait.get(&share_of(&o)), "outbox": self.outbox.len(), "in_flight": self.in_flight.len(),
            "input_route": place.is_none(),
            "why": format!("decided {} game hours before its post, over its kind's {}: {why}; its lane is asked again on the current picture", st.now - st.decided, st.tolerance)}));
        self.ledger.release(&o);
        self.outcome(
            &o,
            st.now,
            Result_::Deferred(format!("stale_at_post:{}:{}:asked", st.decided, st.now)),
        );
        self.asking.push(Asked {
            order: o,
            queued,
            place,
            stale: st,
        });
    }

    /// THE ASKED ORDERS ENDED by what their lanes decided this hour (`ran`: the lanes that ran;
    /// `sent`: the hour's orders past the gates; `held`: those the gates refused or held, with
    /// why). A lane that decided the same effect on the same objects (or the same id) again
    /// CONFIRMS it: the order goes back to its place in the outbox and the new decision replaces it
    /// there ([`Core::enqueue`]); from the input queue the new decision goes its way. The same
    /// objects with another effect REPLACE it. A new decision the gates refused or held carries
    /// the order's end (its refusal is the lane's). A lane that ran and decided neither WITHDRAWS
    /// it (Deferred `stale_at_post:<d>:<n>:withdrawn`, a row). A shed lane's order stays asked.
    fn settle_asked(
        &mut self,
        ran: &[&'static str],
        sent: &[Order],
        held: &[&Order],
        records: &mut Vec<Value>,
        now: GameHour,
    ) {
        let mut back: Vec<(usize, Order, GameHour)> = Vec::new();
        for a in std::mem::take(&mut self.asking) {
            if !ran.contains(&a.order.lane) {
                self.asking.push(a);
                continue;
            }
            let o = &a.order;
            let key = effect_key(o);
            let same = |n: &Order| {
                n.lane == o.lane
                    && (n.id == o.id
                        || (!o.objects.is_empty()
                            && n.objects == o.objects
                            && effect_key(n) == key))
            };
            let other =
                |n: &Order| n.lane == o.lane && !o.objects.is_empty() && n.objects == o.objects;
            let (verdict, by) = if let Some(n) = sent.iter().find(|n| same(n)) {
                ("confirmed", Some(n.id.clone()))
            } else if let Some(n) = held.iter().find(|n| same(n)) {
                ("refused", Some(n.id.clone()))
            } else if let Some(n) = sent
                .iter()
                .find(|n| other(n))
                .or_else(|| held.iter().copied().find(|n| other(n)))
            {
                ("replaced", Some(n.id.clone()))
            } else {
                ("withdrawn", None)
            };
            records.push(json!({"v": 1, "hour": now, "by": "core:post", "kind": "asked_settled", "verdict": verdict, "lane": o.lane, "id": o.id,
                "tool": o.tool, "by_id": by, "decided_hour": a.stale.decided, "asked_hour": a.stale.now, "tolerance_hours": a.stale.tolerance,
                "input_route": a.place.is_none(),
                "why": match verdict {
                    "confirmed" => "its lane decided the same effect again on the current picture: the new decision takes its place",
                    "refused" => "its lane decided it again and the core's rules refused or held the new decision: that refusal is its end",
                    "replaced" => "its lane decided another effect on the same objects on the current picture",
                    _ => "its lane ran on the current picture and no longer wants it",
                }}));
            match (verdict, by) {
                ("confirmed", Some(_)) if a.place.is_some() => {
                    back.push((a.place.unwrap_or(0), a.order, a.queued))
                }
                (_, Some(n)) if n != a.order.id => {
                    self.superseded += 1;
                    self.outcome(
                        &a.order,
                        now,
                        Result_::Deferred(format!("superseded by {n}")),
                    );
                }
                // the same id decided again: the new decision's fate is the order's, at the
                // asked order's place in decision order (never behind its chains' younger orders)
                (_, Some(_)) => {
                    if let Some(j) = self.outbox.iter().position(|(o, _)| o.id == a.order.id) {
                        let (o, _) = self.outbox.remove(j);
                        back.push((j, o, a.queued));
                    }
                }
                _ => self.outcome(
                    &a.order,
                    now,
                    Result_::Deferred(format!(
                        "stale_at_post:{}:{}:withdrawn",
                        a.stale.decided, a.stale.now
                    )),
                ),
            }
        }
        // back in decision order: before the first waiting order queued after it (an index taken
        // at the ask is stale once the outbox changed: a Polish bed under a blocked poster put a
        // group's creation back behind its army's younger move, which then went first)
        back.sort_by_key(|(p, _, q)| (*q, *p));
        for (_, o, queued) in back {
            let i = self
                .outbox
                .iter()
                .position(|(_, q)| *q > queued)
                .unwrap_or(self.outbox.len());
            self.outbox.insert(i, (o, queued));
        }
    }

    /// THE WAITING ORDERS JUDGED ON THE HOUR'S PICTURE, before the lanes decide (every hour, the
    /// poster free or not): each order of the outbox and of the input queue gets its [`standing`].
    /// Holds: kept whatever its age (one row "kept_by_picture" once it is past its kind's
    /// tolerance). Gone, satisfied or unknown: dropped (Deferred "judged_at_post", a row with its
    /// inputs, its pending mark released). Unjudged: its kind's tolerance cuts it as before
    /// ([`Core::cut_outbox`]). Returns the lanes that lost an order: they decide again on this
    /// picture in this hour.
    fn judge_waiting(&mut self, pic: &Picture, plan: &Value) -> BTreeSet<&'static str> {
        let now = pic.hour;
        let prev = std::mem::take(&mut self.held_by_picture);
        let prev_unread = std::mem::take(&mut self.unread_now);
        let needs_world = pic.sections.contains_key("armies")
            && self
                .outbox
                .iter()
                .chain(self.ui_queue.iter())
                .any(|(o, _)| judged_on_world(&o.tool));
        let world = needs_world.then(|| world_of(pic, plan));
        let mut lanes = BTreeSet::new();
        let mut keep = Vec::new();
        let mut dropped = Vec::new();
        for (o, queued) in std::mem::take(&mut self.outbox) {
            let decided = self.decided_at.get(&o.id).copied().unwrap_or(queued);
            match standing(&o, world.as_ref(), pic) {
                Standing::Holds(inputs) => {
                    self.hold_by_picture(&o, decided, now, inputs, &prev);
                    keep.push((o, queued));
                }
                Standing::Drop(verdict, reason, inputs) => {
                    self.decided_at.remove(&o.id);
                    dropped.push((o, decided, verdict, reason, inputs));
                }
                Standing::Unread(section, inputs) => {
                    match self.unread(&o, decided, now, section, inputs, &prev_unread) {
                        Some((reason, inputs)) => {
                            self.decided_at.remove(&o.id);
                            dropped.push((o, decided, "unknown", reason, inputs));
                        }
                        None => keep.push((o, queued)),
                    }
                }
                Standing::Unjudged => keep.push((o, queued)),
            }
        }
        self.outbox = keep;
        let mut keep = Vec::new();
        for (o, queued) in std::mem::take(&mut self.ui_queue) {
            let decided = self.decided.get(&o.id).copied().unwrap_or(queued);
            match standing(&o, world.as_ref(), pic) {
                Standing::Holds(inputs) => {
                    self.hold_by_picture(&o, decided, now, inputs, &prev);
                    keep.push((o, queued));
                }
                Standing::Drop(verdict, reason, inputs) => {
                    self.decided.remove(&o.id);
                    dropped.push((o, decided, verdict, reason, inputs));
                }
                Standing::Unread(section, inputs) => {
                    match self.unread(&o, decided, now, section, inputs, &prev_unread) {
                        Some((reason, inputs)) => {
                            self.decided.remove(&o.id);
                            dropped.push((o, decided, "unknown", reason, inputs));
                        }
                        None => keep.push((o, queued)),
                    }
                }
                Standing::Unjudged => keep.push((o, queued)),
            }
        }
        self.ui_queue = keep;
        for (o, decided, verdict, reason, inputs) in dropped {
            self.picture_cut += 1;
            lanes.insert(o.lane);
            self.judge_records.push(json!({"v": 1, "hour": now, "by": "core:post", "kind": "judged_at_post", "verdict": verdict, "reason": reason,
                "lane": o.lane, "id": o.id, "tool": o.tool, "decided_hour": decided, "waited_hours": now - decided, "inputs": inputs,
                "outbox": self.outbox.len(), "in_flight": self.in_flight.len(), "input_queue": self.ui_queue.len(),
                "why": "judged on the hour's picture before its post: what it acts on is gone, its effect already shows, or an input it rests on could not be read; its lane decides again on this picture"}));
            self.ledger.release(&o);
            self.outcome(
                &o,
                now,
                Result_::Deferred(format!("judged_at_post:{verdict}:{reason}")),
            );
        }
        lanes.extend(self.cut_outbox(now));
        lanes
    }

    /// A waiting order whose judging read could not be read this hour: held back (one row when it
    /// starts) while its decision is within its kind's tolerance; past it, the reason to drop it.
    fn unread(
        &mut self,
        o: &Order,
        decided: GameHour,
        now: GameHour,
        section: String,
        inputs: Value,
        prev: &BTreeSet<String>,
    ) -> Option<(String, Value)> {
        let (kind, tolerance, _) = order_tolerance(o);
        if now - decided > tolerance {
            return Some((format!("{section}:unread_past_tolerance"), inputs));
        }
        if !prev.contains(&o.id) {
            self.judge_records.push(json!({"v": 1, "hour": now, "by": "core:post", "kind": "held_unread", "lane": o.lane, "id": o.id,
                "tool": o.tool, "order_kind": kind, "section": section, "decided_hour": decided, "waited_hours": now - decided,
                "tolerance_hours": tolerance, "inputs": inputs,
                "why": "a read it is judged on could not be read: UNKNOWN counts against posting it now; judged again on the next picture"}));
        }
        self.unread_now.insert(o.id.clone());
        None
    }

    /// A waiting order the picture judged holding: kept; past its kind's tolerance, one row.
    fn hold_by_picture(
        &mut self,
        o: &Order,
        decided: GameHour,
        now: GameHour,
        inputs: Value,
        prev: &BTreeMap<String, bool>,
    ) {
        let (kind, tolerance, _) = order_tolerance(o);
        let mut noted = prev.get(&o.id).copied().unwrap_or(false);
        if !noted && now - decided > tolerance {
            noted = true;
            // what holds it: an order of its chain on the input (named), else the poster's batch
            let behind = self.input_blocker(o, now);
            self.judge_records.push(json!({"v": 1, "hour": now, "by": "core:post", "kind": "kept_by_picture", "lane": o.lane, "id": o.id,
                "tool": o.tool, "order_kind": kind, "decided_hour": decided, "waited_hours": now - decided, "tolerance_hours": tolerance, "inputs": inputs,
                "behind": behind, "outbox": self.outbox.len(), "input_queue": self.ui_queue.len(),
                "why": "past its kind's tolerance, but the hour's picture still shows what it acts on as its decision found it: kept until the poster is free (behind: the input order of its chain it waits for)"}));
        }
        self.held_by_picture.insert(o.id.clone(), noted);
    }

    /// WHAT A WAITING ORDER WAITS BEHIND: the oldest order on the input (queued for the input
    /// worker or asked about again) sharing one of its chains ([`chains_of`]): its id, tool, the
    /// chain and its wait in game hours; None when nothing on the input holds it.
    fn input_blocker(&self, o: &Order, now: GameHour) -> Option<Value> {
        let ks = chains_of(o);
        self.ui_queue
            .iter()
            .map(|(x, h)| (x, *h))
            .chain(self.asking.iter().map(|a| (&a.order, a.queued)))
            .filter(|(x, _)| x.id != o.id)
            .find_map(|(x, h)| {
                let k = chains_of(x).into_iter().find(|k| ks.contains(k))?;
                Some(json!({"id": x.id, "tool": x.tool, "chain": k, "waited_hours": now - h}))
            })
    }

    /// The next batch from the outbox, the poster being free: ordered by [`pick_batch`] and cut to
    /// the poster's measured cap; what is left waits.
    fn take_outbox(&mut self, now: GameHour) -> Vec<Order> {
        let hour_ms = self.last_speed.and_then(|v| self.speed.hour_ms_at(v));
        self.post_cap = post_cap(hour_ms, self.order_ms);
        let waiting = std::mem::take(&mut self.outbox);
        // an order the input still has to run (posted earlier, sent back for the UI) is older than
        // every waiting order of its chains: they wait behind it
        // (and an order its lane is asked about again keeps its place in its chains: the younger
        // wait until it is settled)
        let on_input: BTreeSet<String> = self
            .ui_queue
            .iter()
            .map(|(o, _)| o)
            .chain(self.asking.iter().map(|a| &a.order))
            .flat_map(chains_of)
            .collect();
        let mut held = self.unread_now.clone();
        held.extend(
            waiting
                .iter()
                .filter(|(o, _)| chains_of(o).iter().any(|k| on_input.contains(k)))
                .map(|(o, _)| o.id.clone()),
        );
        // the outbox's places (decision order), kept for what goes back
        let place: BTreeMap<String, usize> = waiting
            .iter()
            .enumerate()
            .map(|(i, (o, _))| (o.id.clone(), i))
            .collect();
        let (batch, rest) =
            take_share_holding(waiting, &held, now, &mut self.lane_wait, self.post_cap);
        let (batch, rest) = self.bar_behind_input_route(batch, rest, now, &place);
        self.outbox = rest;
        for (o, queued) in &batch {
            let decided = self.decided_at.remove(&o.id).unwrap_or(*queued);
            let kind = post_tolerance(&o.tool).0;
            *self
                .post_lag
                .entry(kind)
                .or_default()
                .entry(now - decided)
                .or_insert(0) += 1;
            self.input_day.posted(o.lane, now - decided);
        }
        batch.into_iter().map(|(o, _)| o).collect()
    }

    /// THE INPUT ROUTE IN A CHAIN (both Polish wars under the poster's schedules: an order the
    /// batch's answer sent to the input route landed after a younger order of its army posted in
    /// the same batch): an order whose tool's last answer went to the input route, or whose route
    /// is not known yet (UNKNOWN counts against), may land after the batch; the younger orders of
    /// its chains ([`chains_of`]) in the batch go back to the outbox, at their place, and wait
    /// behind it (once on the input queue the input hold keeps them behind). One row each.
    fn bar_behind_input_route(
        &mut self,
        batch: Vec<(Order, GameHour)>,
        mut rest: Vec<(Order, GameHour)>,
        now: GameHour,
        place: &BTreeMap<String, usize>,
    ) -> (Queued, Queued) {
        let mut barred: BTreeMap<String, (String, String, Option<bool>)> = BTreeMap::new();
        let (mut keep, mut back) = (Vec::new(), Vec::new());
        for (o, q) in batch {
            let ks = chains_of(&o);
            if let Some((by, tool, known)) = ks.iter().find_map(|k| barred.get(k)).cloned() {
                self.judge_records.push(json!({"v": 1, "hour": now, "by": "core:post", "kind": "behind_input_route", "lane": o.lane, "id": o.id,
                    "tool": o.tool, "inputs": {"older": by, "older_tool": tool, "older_route_input": known, "chains": ks},
                    "why": "an older order of its chain may go by the input route after this batch: it waits for the next batch, never before it"}));
                for k in ks {
                    barred
                        .entry(k)
                        .or_insert_with(|| (by.clone(), tool.clone(), known));
                }
                back.push((o, q));
                continue;
            }
            let known = self.input_route.get(&o.tool).copied();
            if known != Some(false) {
                for k in ks {
                    barred.insert(k, (o.id.clone(), o.tool.clone(), known));
                }
            }
            keep.push((o, q));
        }
        if !back.is_empty() {
            for (o, _) in &back {
                self.lane_wait.entry(share_of(o)).or_insert(now);
            }
            rest.extend(back);
            rest.sort_by_key(|(o, _)| place.get(&o.id).copied().unwrap_or(usize::MAX));
        }
        (keep, rest)
    }

    /// A batch answer's rows into receipts and outcomes; the orders with no in-process route back.
    fn take_batch(
        &mut self,
        orders: Vec<Order>,
        hour: GameHour,
        ans: &Value,
        rep: &mut SendReport,
    ) -> Vec<Order> {
        let mut alone = Vec::new();
        let by_id: BTreeMap<String, Value> = ans["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["id"].as_str()?.to_string(), r.clone())))
            .collect();
        for o in orders {
            match by_id.get(&o.id).or_else(|| by_id.get(&wire_id(&o.id))) {
                // an order with an in-process route never falls back to the input on its own (live
                // a live 1939 war bed: offensives, training and diplomacy acts went by the input for 3-15 s each,
                // 40-200 game hours at the top speed): it did not run, and goes again by its lane
                Some(r)
                    if r["code"] == "ui_route_only"
                        && (NO_INPUT_FALLBACK.contains(&o.tool.as_str())
                        // every pool owner's kind with an in-process route
                        || crate::exec_owner_lanes::no_input_fallback_of(&o)) =>
                {
                    rep.refused += 1;
                    self.input_route.insert(o.tool.clone(), true);
                    self.refusals.push(
                        json!({"tool": o.tool, "code": "inproc_route_unavailable", "hour": hour}),
                    );
                    self.outcome(
                        &o,
                        hour,
                        Result_::Diverged("never_ran:inproc_route_unavailable".into()),
                    );
                }
                Some(r) if r["code"] == "ui_route_only" => {
                    self.input_route.insert(o.tool.clone(), true);
                    alone.push(o)
                }
                Some(r) => {
                    // a tool once sent to the input route may go there again (the route is the
                    // order's, not the tool's: one move in three of a Polish bed): sticky
                    self.input_route.entry(o.tool.clone()).or_insert(false);
                    rep.receipts += 1;
                    let r = r.clone();
                    if matches!(r["result"].as_str(), Some("refused") | Some("diverged")) {
                        rep.refused += 1;
                        self.refusals
                            .push(json!({"tool": o.tool, "code": r["code"], "hour": hour}));
                    }
                    if !self.take_result(o, hour, &r, true) {
                        rep.settled += 1;
                    }
                }
                None => {
                    rep.missing.push((o.tool.clone(), o.id.clone()));
                    self.outcome(&o, hour, Result_::Diverged("no_receipt".into()));
                }
            }
        }
        alone
    }

    /// The poster's answers that came back since the last turn: receipts and outcomes as at a
    /// send (orders with no in-process route go to the slow path's queue).
    fn take_answers(&mut self, now: GameHour) -> SendReport {
        let mut rep = SendReport::default();
        let Some(rx) = &self.answers else { return rep };
        let got: Vec<PostAnswer> = rx.try_iter().collect();
        for a in got {
            rep.answers += 1;
            rep.answered_orders += a.ids.len();
            rep.ms_max = rep.ms_max.max(a.ms);
            if !a.ids.is_empty() {
                let per = a.ms / a.ids.len() as f64;
                self.order_ms = if self.order_ms > 0.0 {
                    0.7 * self.order_ms + 0.3 * per
                } else {
                    per
                };
            }
            for (kind, lag) in &a.lags {
                *self
                    .post_lag
                    .entry(kind)
                    .or_default()
                    .entry(*lag)
                    .or_insert(0) += 1;
            }
            let orders: Vec<Order> = a
                .ids
                .iter()
                .filter_map(|id| self.in_flight.remove(id).map(|x| x.0))
                .collect();
            match a.answer {
                Ok(ans) => {
                    self.batch = Some(true);
                    let alone = self.take_batch(orders, a.hour, &ans, &mut rep);
                    rep.queued += alone.len();
                    self.decided
                        .extend(alone.iter().map(|o| (o.id.clone(), a.hour)));
                    self.ui_queue.extend(alone.into_iter().map(|o| (o, now)));
                }
                Err(e) => {
                    for o in orders {
                        rep.refused += 1;
                        self.refusals
                            .push(json!({"tool": o.tool, "code": e.code, "hour": a.hour}));
                        self.outcome(&o, a.hour, Result_::Diverged("never_ran".into()));
                    }
                }
            }
        }
        rep
    }

    /// The game's refusals since the last call (tool, code, hour): the hour row's evidence.
    pub fn take_refusals(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.refusals)
    }

    /// The receipt's result; true when the order now waits for a verdict or a sign.
    fn take_result(&mut self, o: Order, hour: GameHour, r: &Value, batched: bool) -> bool {
        let code = r["code"].as_str().unwrap_or("").to_string();
        // the tool answered that what the order asks already stands, read back (an attached
        // offensive re-sent): applied, never pending
        if r["receipt"]["result"] == "already_attached" {
            self.outcome(&o, hour, Result_::Applied);
            self.settled
                .insert(wire_id(&o.id), (o, Result_::Applied, hour));
            return false;
        }
        let final_now = match r["result"].as_str() {
            Some("refused") => Some(Result_::Refused(code)),
            Some("diverged") => Some(Result_::Diverged(code)),
            Some("applied") if o.expect.is_none() => Some(Result_::Applied),
            _ => None,
        };
        if let Some(res) = final_now {
            self.outcome(&o, hour, res.clone());
            // the server hands it over once more (at_send); an old one never handed over is dropped
            self.settled.retain(|_, (_, _, h)| hour - *h < 48);
            self.settled.insert(wire_id(&o.id), (o, res, hour));
            return false;
        }
        match r["result"].as_str() {
            Some("applied") | Some("pending") => {
                self.outcome(&o, hour, Result_::Pending);
                self.pending.push(Sent {
                    order: o,
                    hour,
                    pictures: 0,
                    batched,
                });
                return true;
            }
            _ => self.outcome(&o, hour, Result_::Diverged("no_result".into())),
        }
        false
    }

    fn write_records(&self, records: &[Value]) {
        crate::alert_ledger::tap(records);
        let Some(path) = &self.record else { return };
        if records.is_empty() {
            return;
        }
        crate::exec_units::directives::mirror(path, records);
        let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        else {
            return;
        };
        let mut buf = String::new();
        for r in records {
            buf.push_str(&r.to_string());
            buf.push('\n');
        }
        let _ = f.write_all(buf.as_bytes());
    }

    /// Orders still waiting for the picture to show them.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// The first queued input-route order, taken off the queue.
    /// The next queued order for the shared input: unit orders and event answers first, then the
    /// rest, each in the order queued (a live bed: an officer-corps order held the controller 7 s
    /// and both group fronts queued behind it were refused input_busy).
    pub fn take_ui_first(&mut self) -> Option<(Order, GameHour)> {
        // within a rank a group's own plan orders go first: one arrow moves the group's whole
        // front, a division's move one division
        let i = (0..self.ui_queue.len()).min_by_key(|i| {
            (
                input_rank(&self.ui_queue[*i].0),
                !is_group_plan(&self.ui_queue[*i].0),
                *i,
            )
        })?;
        Some(self.ui_queue.remove(i))
    }

    /// THE INPUT WORKER'S NEXT ORDER within the run's budget ([`input_turn`]): None when the queue
    /// is empty or the run yields (the order stays queued; a long order held gets one row).
    pub fn next_input(&mut self, run_ms: f64, now: GameHour) -> Option<(Order, GameHour)> {
        let mut by_rank: Vec<usize> = (0..self.ui_queue.len()).collect();
        by_rank.sort_by_key(|i| {
            (
                input_rank(&self.ui_queue[*i].0),
                !is_group_plan(&self.ui_queue[*i].0),
                *i,
            )
        });
        let hour_ms = self.last_speed.and_then(|v| self.speed.hour_ms_at(v));
        // a long order held behind a lower tier lets the next queued order try its turn, never a
        // younger order of its chains ([`chains_of`])
        let mut blocked: BTreeSet<String> = BTreeSet::new();
        // THE WAIT NEVER CLOSES A CIRCLE (a 1936 bed: Army 1's move on the input queue waited
        // for a lower tier, and the lower tier was its own army's front in the outbox, held behind
        // that move by its chain: neither ran for 240 game days, 236 fronts decided, 2 sent): an
        // order the long one holds cannot go before it, so it is no reason for it to wait. The
        // outbox orders held behind ANY input-queue chain wait for the input as well: none counts.
        let on_input: BTreeSet<String> = self
            .ui_queue
            .iter()
            .map(|(o, _)| o)
            .chain(self.asking.iter().map(|a| &a.order))
            .flat_map(chains_of)
            .collect();
        for i in by_rank {
            let (o, h) = &self.ui_queue[i];
            let ks = chains_of(o);
            if ks.iter().any(|k| blocked.contains(k)) {
                blocked.extend(ks);
                continue;
            }
            let cost = self.input_cost.get(&o.tool).copied();
            let tier = post_tier(o, now - h);
            let waits_behind_input = |x: &Order| chains_of(x).iter().any(|k| on_input.contains(k));
            let shares_chain = |x: &Order| chains_of(x).iter().any(|k| ks.contains(k));
            let lower: Vec<&str> = self
                .outbox
                .iter()
                .filter(|(x, _)| !waits_behind_input(x))
                .chain(self.ui_queue.iter().filter(|(x, _)| !shares_chain(x)))
                .filter(|(x, d)| x.id != o.id && post_tier(x, now - d) < tier)
                .map(|(x, _)| x.id.as_str())
                .collect();
            let inputs = json!({"cost_ms": cost, "hour_ms": hour_ms, "run_ms": run_ms, "tier": tier, "lower_tier_waiting": lower.len(), "first_lower": lower.first()});
            match input_turn(run_ms, hour_ms, cost, !lower.is_empty()) {
                Err("long_order_waits_for_a_lower_tier") => {
                    blocked.extend(ks);
                    if self.input_long_noted.insert(o.id.clone()) {
                        self.judge_records.push(json!({"v": 1, "hour": now, "by": "core:input", "kind": "input_long_held", "lane": o.lane, "id": o.id,
                            "tool": o.tool, "inputs": inputs,
                            "why": "its own wall passes the game hour (or is not measured) and cannot be split: it waits while an order of a lower tier waits; its wait raises it"}));
                    }
                }
                Err(_) => {
                    self.input_yields += 1;
                    return None;
                }
                Ok(long) => {
                    if long {
                        self.judge_records.push(json!({"v": 1, "hour": now, "by": "core:input", "kind": "input_long", "lane": o.lane, "id": o.id,
                            "tool": o.tool, "inputs": inputs,
                            "why": "its own wall passes the game hour (or is not measured yet): taken alone at a run's start, nothing of a lower tier waits"}));
                    }
                    self.input_long_noted.remove(&o.id);
                    return Some(self.ui_queue.remove(i));
                }
            }
        }
        None
    }

    /// An input order's measured wall: the tool's cost (smoothed) and, past the hour's budget,
    /// the wall over it on the hour's row.
    pub fn input_ran_ms(&mut self, tool: &str, ms: f64) {
        let c = self.input_cost.entry(tool.to_string()).or_insert(ms);
        *c = 0.7 * *c + 0.3 * ms;
        if let Some(h) = self.last_speed.and_then(|v| self.speed.hour_ms_at(v)) {
            self.input_over_ms += (ms - h).max(0.0);
        }
    }

    /// The whole input queue, taken out; decisions older than their kind's tolerance at the
    /// newest picture's hour are dropped there (their lanes decide again).
    pub fn take_ui_queue(&mut self) -> Vec<(Order, GameHour)> {
        let now = self.last_hour.unwrap_or(0);
        let (held, run): (Vec<_>, Vec<_>) = std::mem::take(&mut self.ui_queue)
            .into_iter()
            .partition(|(o, _)| self.unread_now.contains(&o.id));
        self.ui_queue = held;
        run.into_iter()
            .filter(|(o, _)| self.post_check(o, now))
            .collect()
    }

    /// THE STALENESS CHECK of one input-queue order before it runs: false (its lane asked again,
    /// [`Core::ask_again`], at the next hour) when its decision is older than its kind's tolerance
    /// at `now` (0: unknown, it runs); else its lag is counted and it runs.
    pub fn post_check(&mut self, o: &Order, now: GameHour) -> bool {
        let Some(decided) = self.decided.remove(&o.id) else {
            return true;
        };
        let (kind, tolerance, _) = order_tolerance(o);
        let lag = if now > 0 { (now - decided).max(0) } else { 0 };
        // the latest picture judged it holding: it runs whatever its age (judge_waiting)
        if lag > tolerance && !self.held_by_picture.contains_key(&o.id) {
            let st = StaleOrder {
                id: o.id.clone(),
                tool: o.tool.clone(),
                kind,
                decided,
                now,
                tolerance,
            };
            self.ask_again(o.clone(), decided, None, st);
            return false;
        }
        *self
            .post_lag
            .entry(kind)
            .or_default()
            .entry(lag)
            .or_insert(0) += 1;
        self.input_day.posted(o.lane, lag);
        true
    }

    /// The slow path ran a queued order: its tool's answer becomes its receipt and outcome.
    pub fn ui_ran(&mut self, o: Order, hour: GameHour, answer: Result<Value>) {
        let r = self.receipt_of(&o, answer);
        let _ = self.take_result(o, hour, &r, false);
    }

    /// The receipt of an order its own tool ran. A read that only the slow path can make (an
    /// order whose id starts `read:`, e.g. a listing that opens a panel) keeps its answer in the
    /// core's memory as `answer:<id>` for its lane, and counts as applied.
    fn receipt_of(&mut self, o: &Order, answer: Result<Value>) -> Value {
        match answer {
            Ok(v) if o.id.starts_with("read:") => {
                self.mem.insert(format!("answer:{}", o.id), v);
                json!({"result": "applied", "code": null})
            }
            Ok(v) => {
                let status = v["status"]
                    .as_str()
                    .or_else(|| v["receipt"]["status"].as_str())
                    .unwrap_or("");
                json!({"result": match status {
                    "Diverged" => "diverged",
                    "NotApplied" => "refused",
                    "Verified" | "Applied" => "applied",
                    _ => "pending",
                }, "code": v["code"]})
            }
            Err(e) => json!({"result": "refused", "code": e.code}),
        }
    }

    /// The tool arguments a queued order is run with (lease and request id added).
    pub fn ui_args(&self, o: &Order, hour: GameHour, lease: &str) -> Value {
        let mut args = o.args.clone();
        if let Some(m) = args.as_object_mut() {
            m.insert("lease_token".into(), json!(lease));
            m.insert(
                "request_id".into(),
                json!(crate::exec_core::request_id(&format!(
                    "{}:{hour}:{}",
                    self.run, o.id
                ))),
            );
        }
        args
    }
}

impl Memory for Core {
    fn get(&self, key: &str) -> Option<&Value> {
        self.mem.get(key)
    }
    fn hour_of(&self, key: &str) -> Option<GameHour> {
        self.mem.get(key).and_then(Value::as_i64)
    }
}

/// The game speed and pause from the picture's clock section.
pub fn clock_speed(pic: &Picture) -> (Option<u8>, bool) {
    let Some(c) = pic.get("clock") else {
        return (None, false);
    };
    clock_of(c)
}

/// An event window the picture shows open (the events section or read): its first event's name.
fn open_window(pic: &Picture) -> Option<String> {
    let body = pic.get("events").or_else(|| {
        pic.extra
            .iter()
            .find(|(k, _)| k.starts_with("hoi4_events"))
            .map(|(_, v)| v.as_ref())
    })?;
    let e = body["events"].as_array()?.first()?;
    Some(
        e["event"]
            .as_str()
            .or(e["id"].as_str())
            .or(e["title"].as_str())
            .map_or_else(|| e["event"].to_string(), str::to_string),
    )
}

/// The internal speed (0..4, the game's 1..5) and the pause flag of a clock answer
/// (hoi4_overview / hoi4_time); the pause is the flag alone.
pub fn clock_of(c: &Value) -> (Option<u8>, bool) {
    let speed = c["speed"]
        .as_u64()
        .or_else(|| c["date"]["speed"].as_u64())
        .and_then(|s| u8::try_from(s).ok());
    let paused = c["paused"]
        .as_bool()
        .or_else(|| c["date"]["paused"].as_bool())
        .unwrap_or(false);
    (speed, paused)
}

/// One decision record (CONTRACT.md "decision record", v1).
fn record(
    pic: &Picture,
    by: &str,
    kind: &str,
    order: Option<&Order>,
    why: &str,
    rule: Option<Value>,
) -> Value {
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let facts: serde_json::Map<String, Value> = order
        .map(|o| {
            o.facts
                .iter()
                .filter_map(|f| Some((f.clone(), json!(pic.sections.get(f)?.counter))))
                .collect()
        })
        .unwrap_or_default();
    json!({"v": 1, "hour": pic.hour, "unix_ms": unix_ms, "picture": pic.generation,
        "by": by, "kind": kind,
        "chose": order.map(|o| json!({"id": o.id, "order": o.tool, "objects": o.objects,
            "value": o.value, "order_id": o.id})),
        "why": why, "rejected": [], "assumptions": [], "facts": facts, "rule": rule,
        "fact_ages": order.map(|o| pic.fact_ages(&o.facts)), "spread_hours": pic.spread_hours(),
        "refs": {"cause": order.map(|o| o.cause.clone())}})
}

/// Whether the error means the server lacks the batch or the snapshot (an older server).
pub fn missing_tool(e: &Error) -> bool {
    e.code == "unknown_tool" || e.code == "not_available"
}

#[cfg(test)]
#[path = "exec_loop_schedules.rs"]
mod schedules;
#[cfg(test)]
#[path = "exec_loop_tests.rs"]
mod tests;
