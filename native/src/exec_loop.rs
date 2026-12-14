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
//! 7. the speed policy: the fastest speed at which every game hour is captured, decided and
//!    ordered, lowered on measured lag ([`SpeedPolicy`]).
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
    /// which term decided the speed this hour (input_route, units_at_war, owner_orders_only, nothing waits)
    pub speed_term: Option<String>,
    pub speed_hours: BTreeMap<String, GameHour>,
    pub faults: Vec<String>,
}

impl HourReport {
    pub fn json(&self) -> Value {
        json!({"hour": self.hour, "advanced": self.advanced, "hours_missed": self.hours_missed, "queued": self.queued,
            "posted": self.posted, "answers": self.answers, "in_flight": self.in_flight, "answered_orders": self.answered_orders, "post_ms_max": self.post_ms_max, "refusals": self.refusals,
            "ms": {"picture": self.picture_ms, "picture_parts": self.picture_parts, "decide": self.decide_ms, "lanes": self.lanes_ms, "records": self.records_ms, "send": self.send_ms, "total": self.total_ms, "between": self.between},
            "lanes": self.lanes_run, "sent": self.sent, "alone": self.alone, "unreceipted": self.unreceipted,
            "refused": self.refused, "deferred": self.deferred,
            "judged": self.judged, "settled_at_send": self.settled_at_send, "speed_order": self.speed_order, "missed_with_work": self.missed_with_work, "speed": self.speed, "speed_reason": self.speed_reason, "speed_verdict": self.speed_verdict, "speed_term": self.speed_term, "speed_hours": self.speed_hours, "faults": self.faults})
    }
}

/// The speed policy ("as fast as possible always"): the highest speed at which
/// every game hour is fully captured, decided and ordered; lower only on measured lag.
///
/// Measured: the wall milliseconds a game hour lasts at each speed seen, and the loop's own
/// milliseconds an hour. Lag = an hour that went by unseen (the picture advanced by more than one
/// hour). One lagged hour in the window steps the speed down at once; a full window (one game day)
/// with no lag and the loop's slowest hour fitting inside the next speed's hour steps it up. A speed
/// never measured is assumed to halve the hour of the one below it (stated, replaced by the
/// measurement as soon as it runs there).
#[derive(Clone, Debug)]
pub struct SpeedPolicy {
    pub max: u8,
    hour_ms: BTreeMap<u8, f64>,
    loop_ms: VecDeque<f64>,
    lagged: VecDeque<bool>,
    last_change: Option<GameHour>,
    /// the last running picture: its hour, wall time and the speed it showed
    last_seen: Option<(GameHour, Instant, u8)>,
    /// the speed the policy last asked for and why (for the decision record)
    pub last_reason: String,
    /// work the core cannot fit (the reason), until nothing waits
    pressure: Option<String>,
    /// the measured wall ms of one core cycle (row to row), smoothed
    pub cycle_ms: f64,
    asked: Option<(u8, GameHour)>,
    paused_since: Option<Instant>,
    /// game hours spent at each speed (0: paused)
    /// ("paused", or "speed N" on the game's own 1..5 scale)
    pub hours_at: BTreeMap<String, GameHour>,
    /// the clock as the last read showed it: the hours up to the next read went at it
    counted: Option<(Option<u8>, bool)>,
    /// the operation running (set by the core from the units lane each hour): while one runs
    /// the war speed is held
    pub operation: Option<String>,
    /// the war speed while the operation runs: (internal speed, the start of its current game
    /// day of judging, the hours of that day in which waiting work went unseen)
    war: Option<(u8, GameHour, u32)>,
    /// set by the core each hour: at war, game hours went by unseen while unit orders waited
    pub war_miss: bool,
    /// set by the core each hour: the player is at war
    pub at_war: bool,
    /// set by the core each hour from the old tick's waiting fact (`tick:waiting`): why tick
    /// work waits (its steps with an order due, or lanes a game day without a turn); None when
    /// nothing of the tick's is due
    pub tick_wait: Option<String>,
    /// the ceiling the tick's waiting work sets: (internal speed, the hour it last moved)
    tick_cap: Option<(u8, GameHour)>,
    /// the ceiling's last reason
    pub tick_last: String,
}

impl Default for SpeedPolicy {
    fn default() -> Self {
        Self {
            // the read's and hoi4_time's speed is the INTERNAL index 0..4 (the game's speeds 1 to
            // 5); 4 is the game's top speed. 0 is the slowest speed, never a pause: the pause is
            // the read's own `paused` flag (a live 1939 war bed: 0 read as paused, the bed crawled at speed 1)
            max: 4,
            hour_ms: BTreeMap::new(),
            loop_ms: VecDeque::new(),
            lagged: VecDeque::new(),
            last_change: None,
            last_seen: None,
            last_reason: String::new(),
            pressure: None,
            cycle_ms: 0.0,
            asked: None,
            paused_since: None,
            hours_at: BTreeMap::new(),
            counted: None,
            operation: None,
            war: None,
            war_miss: false,
            at_war: false,
            tick_wait: None,
            tick_cap: None,
            tick_last: String::new(),
        }
    }
}

/// Why the old tick's work waits, from its waiting fact (`tick:waiting`, written when a tick run
/// ends): its steps with an order due (`order_due`), or the lanes a game day without a turn (the
/// fact's `lanes_without_turn` when it carries them; else a fact a game day old: no tick run
/// ended in a game day, so no lane had a turn). No fact: the tick is not hosted, nothing waits.
pub fn tick_wait(fact: Option<&Value>, hour: GameHour) -> Option<String> {
    let f = fact?;
    let at = f["hour"].as_i64()?;
    let steps = f["steps"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let starved: Vec<&str> = f["lanes_without_turn"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if f["waiting"] == json!(true) && f["order_due"] == json!(true) {
        return Some(format!("tick steps with an order due: {}", if steps.is_empty() { "unnamed" } else { &steps }));
    }
    if !starved.is_empty() {
        return Some(format!("{} tick lanes a game day without a turn: {}", starved.len(), starved.iter().take(6).copied().collect::<Vec<_>>().join(", ")));
    }
    (hour - at >= DAY).then(|| format!("no tick run ended for {} game hours: no tick lane had a turn", hour - at))
}


impl SpeedPolicy {
    /// The window: one game day of hours.
    pub const WINDOW: usize = DAY as usize;
    /// Wall seconds an unexplained pause stands in an unattended run before the core undoes it
    /// (the default of the plan's `speed.pause_grace_s`).
    pub const PAUSE_GRACE_S: u64 = 45;

    /// Feeds one picture: its hour, the game speed and pause, the loop's milliseconds for the
    /// previous hour. `now` is the wall clock of the picture.
    pub fn observe(
        &mut self,
        hour: GameHour,
        speed: Option<u8>,
        paused: bool,
        loop_ms: f64,
        now: Instant,
    ) {
        // an hour's length is measured only from an interval that ran wholly at one speed: both
        // pictures show it (a live war bed booked intervals that changed speed inside them to the
        // new speed: the second speed's entry was polluted and the policy skipped it)
        if let (Some((h0, t0, s0)), Some(s), false) = (self.last_seen, speed, paused) {
            if hour > h0 && s0 == s {
                let per = now.duration_since(t0).as_secs_f64() * 1000.0 / (hour - h0) as f64;
                let e = self.hour_ms.entry(s).or_insert(per);
                *e = 0.8 * *e + 0.2 * per;
                self.lagged.push_back(hour - h0 > 1);
                self.loop_ms.push_back(loop_ms);
                while self.lagged.len() > Self::WINDOW {
                    self.lagged.pop_front();
                }
                while self.loop_ms.len() > Self::WINDOW {
                    self.loop_ms.pop_front();
                }
            }
        }
        match (paused, speed) {
            (false, Some(s)) => self.last_seen = Some((hour, now, s)),
            _ => self.last_seen = None,
        }
    }

    /// One game hour's core work (ms), smoothed (the peace rule's fit under pressure).
    pub fn cycle(&mut self, c: f64) {
        self.cycle_ms = if self.cycle_ms > 0.0 { 0.7 * self.cycle_ms + 0.3 * c } else { c };
    }

    /// The fastest speed (at most `top`) whose game hour, measured or derived, holds `cycle` ms.
    fn fits(&self, top: u8, cycle: f64) -> Option<u8> {
        (0..=top).rev().find(|v| self.hour_ms_at(*v).is_some_and(|h| h >= cycle))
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

    /// THE SPEED POLICY (one place, one writer; the owner, 13 Dec: "as fast as possible
    /// always"). The target is the game's top speed (`max`). The core lowers it by ONE step only
    /// while a lane has work it cannot fit (`pressure`: at war, an hour went by unseen while
    /// orders waited for their judgement), and raises it back to the top as soon as nothing
    /// waits. Hours missed with nothing due never count. A paused game gets no order here: the
    /// core's PauseWatch undoes a pause our own order made and leaves anyone else's. Returns the
    /// order's args and records the reason.
    pub fn want(&mut self, hour: GameHour, speed: Option<u8>, paused: bool, pressure: Option<String>, hold: bool, now: Instant) -> Option<Value> {
        let s = speed?;
        // THE OLD TICK'S WAITING WORK SETS A CEILING, ONE STEP AT A TIME (q67 beds: the tick ran
        // 4 times in 5 peace days and once a game day at war, every lane a game day without a
        // turn each day, while the speed stood at the top 775 of 777 and 2,173 of 2,789 hours):
        // down one when tick work with an order due waits or a lane went a game day without a
        // turn, and down one more each further game day it still does; up one after a game day
        // with none; the ceiling goes when it is back at the top (then nothing of the tick's is
        // due and the top is the speed)
        if !paused {
            let top = self.max;
            let cap = match (self.tick_cap, &self.tick_wait) {
                (None, Some(why)) => {
                    let v = s.min(top).saturating_sub(1);
                    self.tick_reason(format!("the old tick's work waits ({why}): one step down"), hour);
                    Some((v, hour))
                }
                (Some((v, at)), Some(why)) if hour - at >= DAY => {
                    self.tick_reason(format!("the old tick's work still waits a game day on ({why}): one step down"), hour);
                    Some((v.saturating_sub(1), hour))
                }
                (Some((v, at)), None) if hour - at >= DAY => {
                    if v + 1 >= top {
                        self.tick_reason("a game day with none of the old tick's work waiting: the ceiling goes".into(), hour);
                        None
                    } else {
                        self.tick_reason("a game day with none of the old tick's work waiting: one step up".into(), hour);
                        Some((v + 1, hour))
                    }
                }
                (c, _) => c,
            };
            self.tick_cap = cap;
        }
        let want = self.want_below_cap(hour, s, paused, pressure, hold, now);
        // (a paused game gets no speed write: a pause is the pause watch's)
        if paused {
            return want;
        }
        let Some((cap, _)) = self.tick_cap else { return want };
        // the ceiling applies to what the rules want and to the speed the game runs at
        let target = want.as_ref().and_then(|w| w["speed"].as_u64()).map_or(s, |v| v as u8);
        if target <= cap {
            return want;
        }
        if s == cap || self.asked.is_some_and(|(a, h)| a == cap && hour - h < 6) {
            return None;
        }
        self.asked = Some((cap, hour));
        self.last_change = Some(hour);
        self.last_reason = format!("{} (ceiling: the game's speed {})", self.tick_last, u32::from(cap) + 1);
        Some(json!({"speed": cap}))
    }

    fn tick_reason(&mut self, why: String, hour: GameHour) {
        self.tick_last = format!("hour {hour}: {why}");
    }

    fn want_below_cap(&mut self, hour: GameHour, s: u8, paused: bool, pressure: Option<String>, hold: bool, now: Instant) -> Option<Value> {
        if paused {
            // a pause is undone only when an order of ours began it (PauseWatch); one nobody of
            // ours made is left alone: the speed writer neither resumes it nor writes over it
            let _ = (hold, now);
            self.paused_since.get_or_insert(now);
            return None;
        }
        self.paused_since = None;
        let top = self.max;
        // pressure holds while it lasts; it clears only when nothing waits
        if let Some(why) = pressure {
            self.pressure = Some(why);
        }
        // WHILE AN OPERATION RUNS THE SPEED IS JUDGED BY WHAT DELAY COSTS, ONE STEP AT A TIME
        // (a live war bed: the speed held to the day's slowest core hour sat at the slowest
        // speed for 579 of 1,118 hours, 26.4 s of wall per game day, the core idle 92% of it).
        // The measure is the game hours in which unit orders waited and went unseen: a single
        // such hour in a game day passes; a second steps the speed DOWN one; a whole game day
        // without one steps it UP one. Hours missed while nothing waited cost nothing: a group
        // plan executing by itself runs at the top speed, the core judging what it can. Input
        // orders never move it (the input worker sets the speed its own order needs).
        // at war with or without an operation the lane names (a live bed with no army group
        // published none: the peace rule ran and jumped to the top on one quiet hour)
        if let Some(op) = self.operation.clone().or_else(|| self.at_war.then(|| "war".to_string())) {
            let (mut v, mut start, mut misses) = self.war.unwrap_or((s.min(top), hour, 0));
            if self.war_miss {
                misses += 1;
            }
            let mut why = None;
            if misses >= 2 && v > 0 {
                why = Some(format!("operation {op}: {misses} game hours today with unit orders waiting went unseen at the game's speed {}: one step down", u32::from(v) + 1));
                v -= 1;
                start = hour;
                misses = 0;
            } else if hour - start >= DAY {
                if misses == 0 && v < top {
                    why = Some(format!("operation {op}: a game day at the game's speed {} with no hour of waiting work unseen: one step up", u32::from(v) + 1));
                    v += 1;
                }
                start = hour;
                misses = 0;
            }
            self.war = Some((v.min(top), start, misses));
            if let Some(w) = why {
                self.last_reason = w;
            } else if self.last_reason.is_empty() || !self.last_reason.starts_with("operation") {
                self.last_reason = format!("operation {op}: the speed it ran at, judged by unseen hours of waiting work");
            }
            let v = v.min(top);
            if s == v || self.asked.is_some_and(|(a, h)| a == v && hour - h < 6) {
                return None;
            }
            self.asked = Some((v, hour));
            self.last_change = Some(hour);
            return Some(json!({"speed": v}));
        }
        self.war = None;
        // under pressure: the fastest speed whose measured game hour is no shorter than the
        // core's measured cycle (every hour with work seen); a speed never measured is assumed
        // to halve the hour of the one below it (hour_ms_at); with nothing measured, one step
        let (target, why) = match &self.pressure {
            Some(w) => {
                let fits = self.fits(top, self.cycle_ms);
                match (fits, self.cycle_ms > 0.0) {
                    (Some(v), true) => (v, format!("{w}: the core's cycle {:.0} ms fits a game hour at speed {} ({:.0} ms)",
                        self.cycle_ms, u32::from(v) + 1, self.hour_ms_at(v).unwrap_or(0.0))),
                    (None, true) if self.hour_ms_at(0).is_some() => (0, format!("{w}: the core's cycle {:.0} ms is longer than a game hour at every speed (slowest {:.0} ms)",
                        self.cycle_ms, self.hour_ms_at(0).unwrap_or(0.0))),
                    _ => (top.saturating_sub(1), format!("one step below the top: {w} (no game hour measured yet)")),
                }
            }
            None => (top, format!("nothing waits: the top speed (core cycle {:.0} ms, game hour at the top {})",
                self.cycle_ms, self.hour_ms_at(top).map_or("unmeasured".to_string(), |h| format!("{h:.0} ms")))),
        };
        // the same speed is asked again only after six game hours without it (no order churn)
        if s == target || self.asked.is_some_and(|(v, h)| v == target && hour - h < 6) {
            return None;
        }
        self.asked = Some((target, hour));
        self.last_change = Some(hour);
        self.last_reason = why;
        Some(json!({"speed": target}))
    }

    /// The last ask was not taken: the next hour may ask again.
    pub fn forget_ask(&mut self) {
        self.asked = None;
    }

    /// Nothing waits any more: the pressure clears (the next `want` raises to the top).
    pub fn clear(&mut self) {
        self.pressure = None;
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
pub fn left_paused(tool: &str, order: bool, before: Option<bool>, after: Option<bool>) -> Option<String> {
    (order && before == Some(false) && after == Some(true)).then(|| tool.to_string())
}

fn take_left_paused() -> Vec<String> {
    LEFT_PAUSED.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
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
}

impl PauseWatch {
    /// The clock ran at the last look (or none was taken yet).
    pub fn running_now(&self) -> bool {
        self.running != Some(false)
    }

    /// Unpause tries after which a pause of ours still standing is the louder fault.
    pub const LOUD: u32 = 3;

    /// One look at the clock: `paused` as read, `orders` of ours around the change (noted as
    /// leaving it paused, or in flight). Rows for the record, faults for the hour's report.
    /// `window`: an event or menu the picture shows open (the game's own pause: answered by the
    /// events lane, unpaused by the core). `grace`: in an unattended run (the plan's
    /// `speed.alone`), the wall seconds after which an unexplained pause is undone; None in an
    /// attended run (a human's pause is never fought).
    #[allow(clippy::too_many_arguments)]
    pub fn look(&mut self, hour: GameHour, paused: bool, orders: &[String], window: Option<&str>, grace: Option<u64>, now: Instant,
        rows: &mut Vec<Value>, faults: &mut Vec<String>) -> PauseAct {
        self.running = Some(!paused);
        if !paused {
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
        if let Some(win) = window {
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
                if stood >= g && self.theirs_tried.is_none_or(|t| now.duration_since(t).as_secs() >= g) {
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
    queued(tools, "hoi4_time", args, crate::controller_queue::Priority::Economy)
}

/// An order's call through the controller's queue: while another input action holds the shared
/// controller it waits there by its priority (unit orders and event answers first: `input_rank`
/// 0) until the priority's deadline, served when the holder lets go, then answers as the tool
/// did. (Live: the old loop of eight 250 ms retries on input_busy served 3 orders and failed
/// 4,197 times, taking the game from 1.6 to 7.5 s a game day; the queue serves the order the
/// moment the holder lets go, and the tool runs on this thread, where the queue reads the
/// order's priority and deadline.)
pub fn call_waiting_route(tools: &dyn Tools, tool: &str, args: &Value, rank: u8) -> Result<Value> {
    let p = if rank == 0 { crate::controller_queue::Priority::Urgent } else { crate::controller_queue::Priority::Economy };
    queued(tools, tool, args, p)
}

fn queued(tools: &dyn Tools, tool: &str, args: &Value, p: crate::controller_queue::Priority) -> Result<Value> {
    crate::controller_queue::with_order(p, Some(Instant::now() + p.default_wait()), || tools.call(tool, args))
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
            && match a.get("clock").filter(|c| !c["speed"].is_null() || !c["paused"].is_null()) {
                Some(c) => want.is_none_or(|w| c["speed"].as_u64() == Some(u64::from(w)))
                    && (want.is_none() || c["paused"] != json!(true)),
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
    match a.get("clock").filter(|c| !c["speed"].is_null() || !c["paused"].is_null()) {
        Some(c) => c.clone(),
        None => a["receipt"]["detail"].clone(),
    }
}

/// Method -> the capabilities it needs (methods declare their support). A method
/// is offered only when every capability it needs is proven in a battery bed; with no table read
/// every method is offered and the record says so.
pub const METHODS: &[(&str, &[&str])] = &[
    ("pockets", &["army_front", "army_offensive", "army_plan_execute", "encirclement_candidates"]),
    ("sea_landing", &["naval_invasion", "fleet_mission", "port_control"]),
    ("paradrop", &["paradrop", "air_superiority", "transport_planes"]),
    ("rail", &["railway_build", "supply_read"]),
    ("structure", &["army_create", "army_assign", "army_merge", "field_marshal_assign"]),
    ("border_guard", &["army_front", "front_plan"]),
    ("declaration", &["war_goal_justify", "declare_war", "war_risk"]),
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
        && !matches!(name, "hoi4_orders" | "hoi4_snapshot" | "hoi4_plan_run" | "hoi4_input_lease" | "hoi4_time")
}

/// The core is hosted by the server for the whole run (not inside a plan-run call): set while
/// the host runs it. The old tick then neither runs core hours nor the core's input orders.
pub static CORE_HOSTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The plan and lease the last plan-run call attached (the host core runs with them).
pub static ATTACH: std::sync::Mutex<Option<(std::path::PathBuf, String)>> = std::sync::Mutex::new(None);

/// A plan-run call attaches its plan and lease to the hosted core.
pub fn attach(plan: &std::path::Path, lease: &str) {
    *ATTACH.lock().unwrap_or_else(|e| e.into_inner()) = Some((plan.to_path_buf(), lease.to_string()));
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
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Ok(mut b) = post_rx.recv() {
                // the run is over: batches still queued are not posted
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                // batches queued behind a slow post go out together as one (a live 1939 war bed: 41 batches,
                // 23 answered by the bed's end, the rest waiting behind posts of 5 and 16 s)
                for more in post_rx.try_iter() {
                    if let (Some(a), Some(m)) = (b.args["orders"].as_array_mut(), more.args["orders"].as_array()) {
                        a.extend(m.iter().cloned());
                    }
                    b.ids.extend(more.ids);
                }
                let t = Instant::now();
                let answer = tools.call("hoi4_orders", &b.args);
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                if ans_tx.send(PostAnswer { ids: b.ids, hour: b.hour, answer, ms }).is_err() {
                    break;
                }
            }
        });
        if input_worker {
            scope.spawn(move || input_loop(cores, key, tools, lease, stop));
        }
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = signal.wait(std::time::Duration::from_millis(100));
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let Some(plan) = plan() else { continue };
            let Some(lease) = lease() else { continue };
            let lw = Instant::now();
            let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
            let Some(c) = guard.get_mut(key) else { continue };
            c.lock_wait_ms += lw.elapsed().as_secs_f64() * 1000.0;
            c.beside = true;
            if let Some(rx) = ans_rx.take() {
                c.post = Some(post_tx.clone());
                c.answers = Some(rx);
            }
            match c.hour(tools, &plan, &lease) {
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
        let dropped: Vec<(String, Order, GameHour)> =
            std::mem::take(&mut c.in_flight).into_iter().map(|(id, (o, h))| (id, o, h)).collect();
        let tools: Vec<&str> = dropped.iter().map(|(_, o, _)| o.tool.as_str()).collect();
        eprintln!("[core] {}", json!({"stop": true, "answered_at_stop": late.answered_orders, "in_flight_dropped_at_stop": tools.len(), "tools": tools}));
        for (_, o, h) in dropped {
            c.outcome(&o, h, Result_::Diverged("never_ran:run_call_ended".into()));
        }
        // the input worker's orders still queued at the stop: never ran (decided again next
        // time). Without a worker the queue is the plan-run call's to run, and stays.
        for (o, h) in if input_worker { c.take_ui_queue() } else { Vec::new() } {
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
) {
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let Some(lease) = lease() else { continue };
        // one order at a time from the queue: what is still queued at the stop gets its outcome
        // there (run_core), never lost with a list in hand
        loop {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let next = {
                let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
                let Some(c) = guard.get_mut(key) else { break };
                let Some((o, h)) = c.take_ui_first() else { break };
                let a = c.ui_args(&o, h, &lease);
                let slow = c.input_speed(&o.tool);
                c.input_running = Some(o.tool.clone());
                (o, h, a, slow)
            };
            let (o, h, args, slow) = next;
            let t = Instant::now();
            let out = with_input(|| {
                // the speed that keeps this order inside a game day, set before it (its own key)
                if let Some((v, why)) = &slow {
                    let r = write_clock(tools, &json!({"speed": v, "lease_token": lease, "request_id": format!("input-speed:{h}:{}", o.id)}));
                    eprintln!("[core] {}", json!({"input_speed": v, "for": o.tool, "why": why, "ok": r.is_ok()}));
                }
                call_waiting_route(tools, &o.tool, &args, input_rank(&o))
            });
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            eprintln!("[core] {}", json!({"input_order": o.tool, "ms": ms, "ok": out.is_ok()}));
            let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = guard.get_mut(key) {
                c.input_ran_ms(&o.tool, ms);
                c.input_running = None;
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
    input_ms: BTreeMap<String, f64>,
    /// the game's refusals at the post (tool, code, hour)
    refusals: Vec<Value>,
    /// verdict records of the judging (written with the hour's records)
    judge_records: Vec<Value>,
    /// the pause told apart by what began it (see [`PauseWatch`]), and its faults for the next row
    pub pause: PauseWatch,
    pause_faults: Vec<String>,
    /// an event the last picture showed open (the game's own reason for a pause)
    open_window: Option<String>,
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
            input_ms: BTreeMap::new(),
            refusals: Vec::new(),
            judge_records: Vec::new(),
            pause: PauseWatch::default(),
            pause_faults: Vec::new(),
            open_window: None,
        }
    }

    /// One look at the pause (every picture and every clock probe, new hour or not): a pause of
    /// our own order is undone at once; someone else's is left alone (see [`PauseWatch`]).
    fn pause_look(&mut self, tools: &dyn Tools, plan: &Value, hour: GameHour, paused: bool, lease: &str) {
        let mut orders = take_left_paused();
        if paused && orders.is_empty() && self.pause.running_now() {
            orders.extend(self.in_flight.values().map(|(o, _)| o.tool.clone()));
            orders.extend(self.input_running.iter().cloned());
        }
        let mut rows = Vec::new();
        // the unattended run's marker: the plan's speed.alone (no human in the game)
        let grace = (plan["speed"]["alone"] == json!(true))
            .then(|| plan["speed"]["pause_grace_s"].as_u64().unwrap_or(SpeedPolicy::PAUSE_GRACE_S));
        let window = self.open_window.clone();
        if let PauseAct::Unpause(n) = self.pause.look(hour, paused, &orders, window.as_deref(), grace, Instant::now(), &mut rows, &mut self.pause_faults) {
            let mut args = json!({"paused": false});
            args["request_id"] = json!(format!("{}:unpause:{hour}:{n}", self.run));
            args["lease_token"] = json!(lease);
            let t = Instant::now();
            let verdict = match write_clock(tools, &args) {
                Ok(a) => json!({"ok": clock_read_back(&a, None), "read_back": clock_of_answer(&a), "route": a["route"].clone(),
                    "ms": t.elapsed().as_secs_f64() * 1000.0}),
                Err(e) => json!({"ok": false, "code": e.code, "message": e.message}),
            };
            rows.push(json!({"v": 1, "hour": hour, "by": "core:pause", "kind": "unpause", "try": n,
                "chose": {"order": "hoi4_time", "args": args}, "verdict": verdict}));
        }
        for r in &rows {
            eprintln!("[pause] {r}");
        }
        self.judge_records.extend(rows);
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
    pub fn hour(&mut self, tools: &dyn Tools, plan: &Value, lease: &str) -> Result<Option<HourReport>> {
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
        let (speed, paused) = clock_speed(&pic);
        self.speed
            .observe(pic.hour, speed, paused, self.last_loop_ms, began);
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
        rep.picture_parts = json!({"snapshot": snapshot_ms, "server": pic.server_ms, "extra": extra_ms});
        let (judged, unanswered) = self.judge(&pic, true);
        rep.judged = judged + std::mem::take(&mut self.judged_between);
        for (tool, id, since) in unanswered {
            // an order that went out and in two newer pictures had neither a verdict nor a sign in
            // the picture: nothing reached the game, or nothing reports it
            let key = format!("fault:order_unanswered:{tool}");
            self.mem.insert(key, json!({"order": id, "since": since, "hour": pic.hour}));
            rep.faults.push(format!("order_unanswered:{tool}:{id}"));
        }

        // decide
        let t = Instant::now();
        let mut orders: Vec<Order> = Vec::new();
        let mut records: Vec<Value> = std::mem::take(&mut self.judge_records);
        let mem_view = self.mem.clone();
        for l in self.lanes.iter_mut() {
            if !l.due(&pic, &mem_view) {
                continue;
            }
            let lane_t = Instant::now();
            let outcomes = self.outcomes.remove(l.name()).unwrap_or_default();
            let broken: Vec<Assumption> = Vec::new();
            let Decision {
                orders: o,
                writes,
                requests,
                records: lane_records,
            } = l.decide(&pic, &mem_view, plan, &outcomes, &broken);
            rep.lanes_ms.insert(l.name().to_string(), lane_t.elapsed().as_secs_f64() * 1000.0);
            let unix_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            for mut r in lane_records {
                if let Some(m) = r.as_object_mut() {
                    m.insert("v".into(), json!(1));
                    m.insert("hour".into(), json!(pic.hour));
                    m.insert("picture".into(), json!(pic.generation));
                    m.insert("unix_ms".into(), json!(unix_ms));
                    m.entry("by").or_insert_with(|| json!(format!("lane:{}", l.name())));
                }
                records.push(r);
            }
            rep.lanes_run.push(l.name());
            orders.extend(o);
            for w in writes {
                self.mem.insert(w.key, w.value);
            }
            for r in requests {
                let key = format!("request:{}", r.key);
                if let std::collections::btree_map::Entry::Vacant(slot) = self.mem.entry(key) {
                    records.push(record(&pic, &format!("lane:{}", r.default.lane), "ask",
                        Some(&r.default), &format!("asks {} by hour {}", r.answerer, r.deadline), None));
                    slot.insert(
                        json!({"deadline": r.deadline, "answerer": r.answerer,
                            "default": {"lane": r.default.lane, "id": r.default.id, "tool": r.default.tool,
                                "args": r.default.args, "objects": r.default.objects, "cause": r.default.cause}}),
                    );
                }
            }
        }
        orders.extend(self.due_defaults(&pic));
        if guarding {
            let (o, faults) = self.guard_orders(&pic);
            orders.extend(o);
            rep.faults.extend(faults);
        }
        rep.decide_ms = t.elapsed().as_secs_f64() * 1000.0;

        // one order per object, every invariant
        let (orders, deferred) = resolve_objects(orders);
        let (orders, mut refused) = check_all(orders, &pic, &self.ledger, &self.rules);
        // the running budget of the batch: the game checks every order against the pools as
        // they stood before the batch, so the core keeps the sum
        let (orders, over) = crate::exec_rules::fit_batch(orders, &pic);
        refused.extend(over);
        for (o, why) in &deferred {
            records.push(record(&pic, &format!("lane:{}", o.lane), "hold", Some(o), why, None));
            self.outcome(o, pic.hour, Result_::Deferred(why.clone()));
        }
        for (o, why) in &refused {
            let (name, rest) = why.split_once(": ").unwrap_or((why, ""));
            let sub = rest.split_once("; first: ").map(|x| x.1.to_string());
            records.push(record(&pic, &format!("rule:{name}"), "refuse", Some(o), rest,
                Some(json!({"name": name, "substitute": sub}))));
            // a rule's refusal goes back to the lane, not into the ledger: only the game's
            // answers hold an order by its cause (a held order would otherwise hold itself)
            let out = Outcome { id: o.id.clone(), lane: o.lane, tool: o.tool.clone(), hour: pic.hour,
                result: Result_::Refused(name.to_string()) };
            self.outcomes.entry(o.lane).or_default().push(out);
        }
        rep.deferred = deferred.len();
        rep.refused = refused.len();

        // speed: an order like any other, from the core (the one writer; see SpeedPolicy::want)
        // the pressure reads the same counter the row prints (missed_with_work): hours missed
        // while orders waited (a live 1939 declaration bed: 2,147 such hours and the writer said "nothing waits",
        // its war test read a section shape the picture does not have)
        let missed = self.last_hour.is_some_and(|h| pic.hour - h > 1);
        let waiting = self.in_flight.len() + self.pending.len() + deferred.len();
        if waiting == 0 && self.input_running.is_none() && self.ui_queue.iter().all(|(o, _)| o.tool == "hoi4_time") {
            self.speed.clear();
        }
        // THE CORE'S OWN WORK PER GAME HOUR, smoothed: the last hour's row less its clock write,
        // plus the same-hour pictures and probes since. Never the wall between rows: at a slow
        // speed that is the game's own hour (a live war bed at speed 1: a 2 s game hour read as
        // a 2-3 s cycle, no speed "fitted" it, and the writer kept speed 1 for the whole bed)
        if self.last_hour.is_some() {
            let c = (self.last_loop_ms - self.last_speed_write_ms).max(0.0) + self.same_hour.1 + self.probes.1;
            self.speed.cycle(c);
        }
        self.last_speed_write_ms = 0.0;
        // an order with ONLY an input route is work that does not fit the top speed: the writer
        // steps down while it waits for the slow path and back once it ran
        let mut input_only: Vec<&str> = self.ui_queue.iter().map(|(o, _)| o.tool.as_str()).filter(|t| *t != "hoi4_time").collect();
        if let Some(t) = &self.input_running {
            input_only.push(t.as_str());
        }
        // WHAT AN HOUR OF DELAY COSTS, by the orders themselves: at war, unit orders and verdicts
        // lose ground by the hour (each waiting unit order is a division or army without its
        // current order); an owner lane's order (research, construction, production, politics)
        // a few hours late costs those hours of one slot, a few hundredths of the slot's day,
        // never more than the wall time a slower speed costs the whole run. So the writer steps
        // down only for unit orders waiting at war across an unseen hour, or for an input-route
        // order (always, for its duration); the row names the term that decided.
        let at_war = pic
            .get("wars")
            .is_some_and(|w| w["wars"]["enemies"].as_array().or(w["enemies"].as_array()).is_some_and(|e| !e.is_empty()));
        let units_waiting = self.in_flight.values().filter(|(o, _)| o.lane == "units").count()
            + self.pending.iter().filter(|p| p.order.lane == "units").count()
            + deferred.iter().filter(|(o, _)| o.lane == "units").count();
        let owners_waiting = waiting.saturating_sub(units_waiting);
        let unseen = pic.hour - self.last_hour.unwrap_or(pic.hour);
        let (pressure, term) = if !input_only.is_empty() {
            (Some(format!("input-route order running or queued: {}", input_only.join(", "))), "input_route")
        } else if missed && at_war && units_waiting > 0 {
            (Some(format!("at war {unseen} game hours went by unseen while {units_waiting} unit orders waited")), "units_at_war")
        } else if missed && owners_waiting > 0 {
            (None, "owner_orders_only: an hour late costs an hour of a slot, not worth a slower game")
        } else {
            (None, "nothing waits")
        };
        if pressure.is_none() && units_waiting == 0 && input_only.is_empty() {
            self.speed.clear();
        }
        rep.speed_term = Some(term.to_string());
        let hold = plan["speed"]["hold_pause"] == json!(true)
            || self.record.as_ref().and_then(|r| r.parent()).is_some_and(|d| d.join("HOLD").exists());
        if let Some(h) = self.last_hour {
            self.speed.count(speed, paused, pic.hour - h);
        }
        // the plan's ceiling (speed.max, the game's 1..5; a test bed's or a host's wish): the
        // writer never asks above it
        self.speed.max = plan["speed"]["max"].as_u64().map_or(4, |m| (m.clamp(1, 5) - 1) as u8);
        // the war speed's measure: at war, hours went by unseen while work waited: unit orders in
        // flight, or what the units lane says is open (a fault row of its own, an execute gate
        // waiting, an own state the enemy holds): the unseen hours are not free when the core
        // cannot know what it would have done in them (a live bed: 267 hours missed while unit
        // orders waited, one own state lost, 544 open fault rows, the speed at the top 97%)
        let lane_open = self.mem.get("units:operation").filter(|v| v["hour"].as_i64().is_some_and(|h| pic.hour - h <= DAY))
            .map(|v| v["open"].as_u64().unwrap_or(0)).unwrap_or(0);
        self.speed.tick_wait = tick_wait(self.mem.get(crate::tick_cadence::WAITING_ROW), pic.hour);
        self.speed.at_war = at_war;
        self.speed.war_miss = missed && at_war && (units_waiting > 0 || lane_open > 0);
        // the operation the units lane runs (its last word within a game day)
        self.speed.operation = self.mem.get("units:operation").filter(|v| {
            v["hour"].as_i64().is_some_and(|h| pic.hour - h <= DAY) && v["ops"].as_array().is_some_and(|a| !a.is_empty())
        }).map(|v| v["ops"].as_array().into_iter().flatten().filter_map(|o| o["op"].as_str()).collect::<Vec<_>>().join(","));
        // while the input worker runs an order the clock is its own (it set the speed the order
        // needs): the writer neither writes nor counts a fault, and restores its speed after
        let worker_owns_clock = self.input_running.is_some();
        let wanted = if worker_owns_clock { None } else { self.speed.want(pic.hour, speed, paused, pressure, hold, Instant::now()) };
        // a write not read back is asked again every hour until the game shows it
        let retry = self.speed_unwritten.as_ref().map(|(a, _)| a.clone()).filter(|a| !worker_owns_clock && !paused && match a["speed"].as_u64() {
            Some(w) => speed.map(u64::from) != Some(w) || paused,
            None => paused,
        });
        if wanted.is_none() && retry.is_none() && !worker_owns_clock {
            self.speed_unwritten = None;
        }
        if let Some(target) = wanted.or(retry) {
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
                Ok(a) => json!({"ok": clock_read_back(a, want), "read_back": clock_of_answer(a), "route": a["route"].clone(), "ms": ms}),
                Err(e) => json!({"ok": false, "code": e.code, "message": e.message, "ms": ms}),
            };
            if verdict["ok"] == json!(true) {
                self.speed_unwritten = None;
            } else {
                // not taken: asked again at the next hour, and every hour until read back
                self.speed.forget_ask();
                let n = self.speed_unwritten.as_ref().map_or(0, |(_, n)| *n) + 1;
                self.speed_unwritten = Some((target.clone(), n));
                rep.faults.push(format!("speed_unwritten:{}:{}x:{}", target, n, verdict["code"].as_str().unwrap_or("not_read_back")));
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
            records.push(record(&pic, &format!("lane:{}", o.lane), "choose", Some(o), &why, None));
        }
        let rt = Instant::now();
        self.write_records(&records);
        rep.records_ms = rt.elapsed().as_secs_f64() * 1000.0;

        // one batch out
        let t = Instant::now();
        let mut s = std::mem::take(&mut self.carry);
        s.add(taken);
        if !orders.is_empty() {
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
                self.mem.insert(format!("fault:no_receipt:{tool}"), json!({"order": id, "hour": pic.hour}));
                rep.faults.push(format!("no_receipt:{tool}:{id}"));
            }
        }
        rep.send_ms = t.elapsed().as_secs_f64() * 1000.0;
        rep.refusals = self.take_refusals();
        rep.in_flight = self.in_flight.len();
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

    fn outcome(&mut self, o: &Order, hour: GameHour, result: Result_) {
        let out = Outcome {
            id: o.id.clone(),
            lane: o.lane,
            tool: o.tool.clone(),
            hour,
            result,
        };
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
        let mut keep = Vec::new();
        let mut n = 0;
        let mut unanswered = Vec::new();
        // results final at the send, handed over once in the orders section: judged now (the
        // outcome was taken at the send; the verdict is counted and recorded)
        for (id, v) in &verdicts {
            if v["at_send"] != json!(true) {
                continue;
            }
            if let Some((o, r, _)) = self.settled.remove(id) {
                n += 1;
                let verdict = v["result"].as_str().unwrap_or("").to_string();
                let mut rec = record(pic, &format!("lane:{}", o.lane), "verdict", Some(&o),
                    &format!("{verdict} at the send{}", v["code"].as_str().map(|c| format!(" ({c})")).unwrap_or_default()), None);
                rec["verdict"] = json!({"result": verdict, "code": v["code"], "tool": o.tool, "at_send": true,
                    "outcome": format!("{r:?}")});
                self.judge_records.push(rec);
            }
        }
        for mut s in std::mem::take(&mut self.pending) {
            if !new_hour {
                // between hours only the verdicts count (no picture of a new hour was seen)
                if let Some(r) = verdicts.get(&s.order.id).and_then(verdict) {
                    self.outcome(&s.order, pic.hour, r);
                    n += 1;
                } else {
                    keep.push(s);
                }
                continue;
            }
            s.pictures += 1;
            if let Some(v) = verdicts.get(&s.order.id) {
                let code = v["code"].as_str().unwrap_or("").to_string();
                let r = match v["result"].as_str() {
                    Some("applied") => Some(Result_::Applied),
                    Some("refused") => Some(Result_::Refused(code)),
                    Some("diverged") => Some(Result_::Diverged(code)),
                    Some("never_ran") => Some(Result_::Diverged("never_ran".into())),
                    _ => None,
                };
                if let Some(r) = r {
                    let mut rec = record(pic, &format!("lane:{}", s.order.lane), "verdict", Some(&s.order),
                        &format!("{} on a newer picture", v["result"].as_str().unwrap_or("")), None);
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
                _ if s.pictures >= UNSEEN_PICTURES => {
                    if s.batched || s.order.expect.is_some() {
                        unanswered.push((s.order.tool.clone(), s.order.id.clone(), s.hour));
                    }
                    self.outcome(&s.order, pic.hour, Result_::Diverged(format!("never_seen since {}", s.hour)));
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
            let mut o = Order::new(lane, d["id"].as_str().unwrap_or(&key), d["tool"].as_str().unwrap_or(""), d["args"].clone());
            o.objects = d["objects"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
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
                    let mut o = Order::new("core", format!("guard:{tag}:{army}"), "hoi4_army_front", c["args"].clone());
                    o.objects = vec![format!("army:{army}")];
                    o.cause = format!("guard:{tag}:{}:{missing}", f["front"].as_str().unwrap_or(""));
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
                self.mem
                    .entry(key)
                    .or_insert_with(|| json!({"since": since, "limit_hours": limit, "missing": short}));
                faults.push(format!("guard_unanswered:{tag}"));
            }
        }
        (orders, faults)
    }

    /// One batch out; orders the batch has no in-process route for (`ui_route_only`) go alone
    /// through their own tool in the same hour. Every order needs a receipt: a result row or its
    /// tool's answer; one without is not counted as sent and is reported.
    fn send(&mut self, tools: &dyn Tools, lease: &str, hour: GameHour, orders: Vec<Order>) -> Result<SendReport> {
        let rid = format!("{}:{hour}", self.run);
        let mut rep = SendReport::default();
        let alone: Vec<Order>;
        if self.batch != Some(false) {
            let list: Vec<Value> = orders
                .iter()
                .map(|o| json!({"id": o.id, "tool": o.tool, "args": o.args}))
                .collect();
            let args = json!({"orders": list, "lease_token": lease, "request_id": rid});
            if let Some(post) = &self.post {
                // the poster thread runs the batch; the hour does not wait on the tools' settle
                // reads (seconds each). Every order is pending until its receipt comes back.
                let ids: Vec<String> = orders.iter().map(|o| o.id.clone()).collect();
                if post.send(PostBatch { args: args.clone(), ids, hour }).is_ok() {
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
            self.ui_queue.extend(alone.into_iter().map(|o| (o, hour)));
            return Ok(rep);
        }
        let mut alone = alone;
        alone.sort_by_key(input_rank);
        for o in alone {
            let mut args = o.args.clone();
            if let Some(m) = args.as_object_mut() {
                m.insert("lease_token".into(), json!(lease));
                m.insert("request_id".into(), json!(crate::exec_core::request_id(&format!("{rid}:{}", o.id))));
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

    /// A batch answer's rows into receipts and outcomes; the orders with no in-process route back.
    fn take_batch(&mut self, orders: Vec<Order>, hour: GameHour, ans: &Value, rep: &mut SendReport) -> Vec<Order> {
        let mut alone = Vec::new();
        let by_id: BTreeMap<String, Value> = ans["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["id"].as_str()?.to_string(), r.clone())))
            .collect();
        for o in orders {
            match by_id.get(&o.id) {
                // an order with an in-process route never falls back to the input on its own (live
                // a live 1939 war bed: offensives, training and diplomacy acts went by the input for 3-15 s each,
                // 40-200 game hours at the top speed): it did not run, and goes again by its lane
                Some(r) if r["code"] == "ui_route_only"
                    && (NO_INPUT_FALLBACK.contains(&o.tool.as_str())
                        // every pool owner's kind with an in-process route
                        || crate::exec_owner_lanes::no_input_fallback_of(&o)) => {
                    rep.refused += 1;
                    self.refusals.push(json!({"tool": o.tool, "code": "inproc_route_unavailable", "hour": hour}));
                    self.outcome(&o, hour, Result_::Diverged("never_ran:inproc_route_unavailable".into()));
                }
                Some(r) if r["code"] == "ui_route_only" => alone.push(o),
                Some(r) => {
                    rep.receipts += 1;
                    let r = r.clone();
                    if matches!(r["result"].as_str(), Some("refused") | Some("diverged")) {
                        rep.refused += 1;
                        self.refusals.push(json!({"tool": o.tool, "code": r["code"], "hour": hour}));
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
            let orders: Vec<Order> = a.ids.iter().filter_map(|id| self.in_flight.remove(id).map(|x| x.0)).collect();
            match a.answer {
                Ok(ans) => {
                    self.batch = Some(true);
                    let alone = self.take_batch(orders, a.hour, &ans, &mut rep);
                    rep.queued += alone.len();
                    self.ui_queue.extend(alone.into_iter().map(|o| (o, now)));
                }
                Err(e) => {
                    for o in orders {
                        rep.refused += 1;
                        self.refusals.push(json!({"tool": o.tool, "code": e.code, "hour": a.hour}));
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
            self.settled.insert(o.id.clone(), (o, Result_::Applied, hour));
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
            self.settled.insert(o.id.clone(), (o, res, hour));
            return false;
        }
        match r["result"].as_str() {
            Some("applied") | Some("pending") => {
                self.outcome(&o, hour, Result_::Pending);
                self.pending.push(Sent { order: o, hour, pictures: 0, batched });
                return true;
            }
            _ => self.outcome(&o, hour, Result_::Diverged("no_result".into())),
        }
        false
    }

    fn write_records(&self, records: &[Value]) {
        let Some(path) = &self.record else { return };
        if records.is_empty() {
            return;
        }
        let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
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

    /// The orders queued for the slow path (taken out: the caller runs them without the lock).
    /// An input tool's measured duration (smoothed).
    pub fn input_ran_ms(&mut self, tool: &str, ms: f64) {
        let e = self.input_ms.entry(tool.to_string()).or_insert(ms);
        *e = 0.7 * *e + 0.3 * ms;
    }

    /// The speed to set before an input order: the fastest under the ceiling whose game day
    /// (24 measured game hours) holds the order's measured duration; None when the current speed
    /// already does, or nothing is measured.
    pub fn input_speed(&self, tool: &str) -> Option<(u8, String)> {
        let d = *self.input_ms.get(tool)?;
        let v = (0..=self.speed.max).rev().find(|v| self.speed.hour_ms_at(*v).is_some_and(|h| 24.0 * h >= d))?;
        if v >= self.speed.max {
            return None;
        }
        Some((v, format!("{tool} takes {d:.0} ms: a game day at speed {} holds it", u32::from(v) + 1)))
    }

    /// The first queued input-route order, taken off the queue.
    /// The next queued order for the shared input: unit orders and event answers first, then the
    /// rest, each in the order queued (a live bed: an officer-corps order held the controller 7 s
    /// and both group fronts queued behind it were refused input_busy).
    pub fn take_ui_first(&mut self) -> Option<(Order, GameHour)> {
        let i = (0..self.ui_queue.len()).min_by_key(|i| (input_rank(&self.ui_queue[*i].0), *i))?;
        Some(self.ui_queue.remove(i))
    }

    pub fn take_ui_queue(&mut self) -> Vec<(Order, GameHour)> {
        std::mem::take(&mut self.ui_queue)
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
            m.insert("request_id".into(), json!(crate::exec_core::request_id(&format!("{}:{hour}:{}", self.run, o.id))));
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
    let body = pic.get("events").or_else(|| pic.extra.iter().find(|(k, _)| k.starts_with("hoi4_events")).map(|(_, v)| v.as_ref()))?;
    let e = body["events"].as_array()?.first()?;
    Some(e["event"].as_str().or(e["id"].as_str()).or(e["title"].as_str()).map_or_else(|| e["event"].to_string(), str::to_string))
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
#[path = "exec_loop_tests.rs"]
mod tests;
