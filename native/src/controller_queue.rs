//! The queue at the shared input controller. An input order that finds the controller in use waits for it, in order
//! of priority (then arrival), until its deadline; only then is it answered `input_busy`, naming who held the
//! controller and for how long. Reads never come here (they take no controller), nor do orders the in-process module
//! serves (the module lanes beside the controller).
//!
//! Priority and deadline come from the caller: `with_order` around the call (the core passes its lane's priority and
//! the order's game hour as a wall deadline). A call without one gets a default from the tool's kind: a unit order or
//! an event answer first, then the economy, then views and the camera; and a wall deadline by that priority.
use crate::error::{Error, Result};
use std::{
    cell::RefCell,
    sync::{Condvar, Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};

/// Higher first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Priority {
    /// views, the camera, anything a player sees but the war does not need
    Cosmetic = 0,
    /// production, research, construction, politics, diplomacy
    Economy = 1,
    /// unit orders and event answers (an open event stops the game's own flow)
    Urgent = 2,
}

impl Priority {
    /// The default wall time an order of this priority waits for the controller.
    pub(crate) fn default_wait(self) -> Duration {
        match self {
            Priority::Urgent => Duration::from_secs(8),
            Priority::Economy => Duration::from_secs(4),
            Priority::Cosmetic => Duration::from_millis(1500),
        }
    }
    /// The default for a call that names none: from the tool's kind.
    pub(crate) fn of_tool(tool: &str) -> Self {
        let k = tool.strip_prefix("hoi4_").unwrap_or(tool);
        let first = k.split('_').next().unwrap_or("");
        match first {
            "army" | "armies" | "division" | "train" | "deploy" | "fleet" | "naval" | "air"
            | "event" | "general" => Priority::Urgent,
            "camera" | "map" | "daynight" | "music" | "look" | "screenshot" => Priority::Cosmetic,
            _ => Priority::Economy,
        }
    }
}

#[derive(Clone, Debug)]
struct Order {
    tool: String,
    priority: Option<Priority>,
    deadline: Option<Instant>,
}

thread_local! {
    static ORDER: RefCell<Option<Order>> = const { RefCell::new(None) };
    /// how long this thread's last controller wait lasted (turn and lock), held or refused
    static WAITED: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// How long this thread waited for the controller since the last take (None: it never asked for it, a read).
pub(crate) fn take_waited() -> Option<Duration> {
    WAITED.with(|w| w.take())
}
fn note_waited(d: Duration) {
    WAITED.with(|w| w.set(Some(w.get().unwrap_or_default() + d)));
}

/// Run `f` with this thread's next controller waits at `priority` until `deadline` (the caller's: an order's game
/// hour turned into wall time).
// the core's API: its lanes wrap their order calls in it (not called from this crate's own paths yet)
pub(crate) fn with_order<R>(
    priority: Priority,
    deadline: Option<Instant>,
    f: impl FnOnce() -> R,
) -> R {
    let before = ORDER.with(|o| {
        o.replace(Some(Order {
            tool: String::new(),
            priority: Some(priority),
            deadline,
        }))
    });
    let r = f();
    ORDER.with(|o| *o.borrow_mut() = before);
    r
}

/// The tool this thread is calling now (the name a waiting order and a holder are known by). Keeps a caller's
/// priority and deadline; cleared when the returned mark is dropped.
pub(crate) fn calling(tool: &str) -> Calling {
    let before = ORDER.with(|o| {
        let prev = o.borrow().clone();
        let mut next = prev.clone().unwrap_or(Order {
            tool: String::new(),
            priority: None,
            deadline: None,
        });
        next.tool = tool.to_string();
        o.replace(Some(next));
        prev
    });
    Calling { before }
}
pub(crate) struct Calling {
    before: Option<Order>,
}
impl Drop for Calling {
    fn drop(&mut self) {
        let before = self.before.take();
        ORDER.with(|o| *o.borrow_mut() = before);
    }
}

fn current() -> (String, Priority, Instant) {
    let o = ORDER.with(|o| o.borrow().clone());
    let tool = o
        .as_ref()
        .map(|o| o.tool.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "unnamed".into());
    let priority = o
        .as_ref()
        .and_then(|o| o.priority)
        .unwrap_or_else(|| Priority::of_tool(&tool));
    let deadline = o
        .as_ref()
        .and_then(|o| o.deadline)
        .unwrap_or_else(|| Instant::now() + priority.default_wait());
    (tool, priority, deadline)
}

#[derive(Default)]
struct State {
    holder: Option<(String, Instant)>,
    /// (priority, arrival, deadline) of every waiting order
    waiting: Vec<(Priority, u64, Instant)>,
    arrivals: u64,
    /// the controller's recent hold, smoothed: how long the next order will wait for one more turn
    hold_est: Option<Duration>,
}

/// THE NEXT ORDER AT THE CONTROLLER (pure): an order that would pass its own deadline if one more
/// hold of `hold_est` went before it is due, and the due go first, earliest deadline first; then
/// priority, then arrival. A declaration or an economy order thus never waits out its validity
/// behind a stream of unit orders, and a unit order still goes before them while they have time.
fn first_waiting(
    waiting: &[(Priority, u64, Instant)],
    now: Instant,
    hold_est: Option<Duration>,
) -> Option<(Priority, u64, Instant)> {
    let due = |d: Instant| hold_est.is_some_and(|h| d.saturating_duration_since(now) <= h);
    waiting.iter().copied().max_by(|a, b| {
        (due(a.2).cmp(&due(b.2)))
            .then_with(|| {
                if due(a.2) && due(b.2) {
                    b.2.cmp(&a.2)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then(a.0.cmp(&b.0))
            .then(b.1.cmp(&a.1))
    })
}

/// Milliseconds the controller was held (by any order), since the process started: the core's day
/// row reads the share of the day's wall it covers.
pub(crate) static HELD_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The queue; one per controller.
pub(crate) struct Gate {
    state: Mutex<Option<State>>,
    turn: Condvar,
}

/// The controller held through the queue: the lock's guard and the queue's turn, let go together.
pub(crate) struct Controlled<'a, T> {
    // declared first: the lock is let go before the next order's turn starts
    guard: MutexGuard<'a, T>,
    _turn: Turn<'a>,
}
impl<T: std::fmt::Debug> std::fmt::Debug for Controlled<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Controlled").field(&*self.guard).finish()
    }
}
impl<T> std::ops::Deref for Controlled<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}
impl<T> std::ops::DerefMut for Controlled<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

pub(crate) struct Turn<'a> {
    gate: &'a Gate,
    tool: String,
    since: Instant,
}
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let held = self.since.elapsed();
        if held > HOLD_BUDGET {
            eprintln!(
                "[controller] {}",
                serde_json::json!({"held_over_budget": self.tool, "held_ms": held.as_millis() as u64,
                    "budget_ms": HOLD_BUDGET.as_millis() as u64})
            );
        }
        HELD_MS.fetch_add(
            held.as_millis() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        let mut s = self.gate.lock();
        if let Some(s) = s.as_mut() {
            s.holder = None;
            // smoothed over about the last four holds
            s.hold_est = Some(s.hold_est.map_or(held, |e| (e * 3 + held) / 4));
        }
        drop(s);
        self.gate.turn.notify_all();
    }
}

/// An input order holding the controller longer than this is named in a [controller] row.
pub(crate) const HOLD_BUDGET: Duration = Duration::from_millis(2500);

impl Gate {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            turn: Condvar::new(),
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<State>> {
        let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
        g.get_or_insert_with(State::default);
        g
    }
    /// How many orders wait in the queue now (a test's barrier: an order has arrived once it is counted).
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.lock().as_ref().map_or(0, |s| s.waiting.len())
    }
    /// Wait for this order's turn: no holder and no waiting order before it. Past the deadline: input_busy naming
    /// the holder.
    pub(crate) fn turn(
        &self,
        tool: &str,
        priority: Priority,
        deadline: Instant,
    ) -> Result<Turn<'_>> {
        let started = Instant::now();
        let mut g = self.lock();
        let s = g.as_mut().unwrap();
        s.arrivals += 1;
        let me = (priority, s.arrivals, deadline);
        s.waiting.push(me);
        loop {
            let s = g.as_mut().unwrap();
            let now = Instant::now();
            let first = first_waiting(&s.waiting, now, s.hold_est);
            if s.holder.is_none() && first == Some(me) {
                s.waiting.retain(|w| *w != me);
                s.holder = Some((tool.to_string(), Instant::now()));
                crate::input_day::note_controller_wait(
                    tool,
                    started.elapsed().as_millis() as u64,
                    false,
                );
                return Ok(Turn {
                    gate: self,
                    tool: tool.to_string(),
                    since: Instant::now(),
                });
            }
            if now >= deadline {
                s.waiting.retain(|w| *w != me);
                let holder = s.holder.clone();
                drop(g);
                crate::input_day::note_controller_wait(
                    tool,
                    started.elapsed().as_millis() as u64,
                    true,
                );
                // an order leaving the queue may make another the first
                self.turn.notify_all();
                return Err(busy(
                    holder
                        .as_ref()
                        .map(|(t, since)| (t.as_str(), since.elapsed())),
                    started.elapsed(),
                ));
            }
            g = self
                .turn
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }
    /// The controller's lock in this order's turn: waits for the turn, then for the lock itself (a holder that
    /// took it outside the queue), both until the deadline.
    pub(crate) fn hold<'a, T>(
        &'a self,
        state: &'a Mutex<T>,
        tool: &str,
        priority: Priority,
        deadline: Instant,
    ) -> Result<Controlled<'a, T>> {
        let asked = Instant::now();
        let turn = self
            .turn(tool, priority, deadline)
            .inspect_err(|_| note_waited(asked.elapsed()))?;
        let started = Instant::now();
        loop {
            match state.try_lock() {
                Ok(guard) => {
                    note_waited(asked.elapsed());
                    return Ok(Controlled { guard, _turn: turn });
                }
                Err(TryLockError::Poisoned(_)) => {
                    return Err(Error::new(
                        "action_uncertain",
                        "Shared controller is poisoned",
                    ))
                }
                Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                    note_waited(asked.elapsed());
                    return Err(busy(
                        Some(("a call outside the queue", started.elapsed())),
                        started.elapsed(),
                    ));
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }
}

fn busy(holder: Option<(&str, Duration)>, waited: Duration) -> Error {
    let who = match holder {
        Some((tool, held)) => format!("held by {tool} for {} ms", held.as_millis()),
        None => "its turn did not come (orders of higher priority)".to_string(),
    };
    Error::new(
        "input_busy",
        format!(
            "Shared controller is in use: {who}; this order waited {} ms, to its deadline",
            waited.as_millis()
        ),
    )
}

/// The controller for this thread's current call (its tool, priority and deadline; see `with_order`).
pub(crate) fn hold_current<'a, T>(
    gate: &'a Gate,
    state: &'a Mutex<T>,
) -> Result<Controlled<'a, T>> {
    let (tool, priority, deadline) = current();
    gate.hold(state, &tool, priority, deadline)
}

#[cfg(test)]
#[path = "controller_queue_tests.rs"]
mod tests;
