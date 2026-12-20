//! A screen-driven action is a transaction against popups. One mechanism for every tool that drives
//! windows (the `ui_action` runner and the division designer):
//!
//! - before: the tool's own notice clearing (`ui::clear_notices_for`) hands every open popup to its
//!   owner: one-option news and information windows (focus or research finished, peace summary, world
//!   tension, a surrender, a finished special project) are closed with their own button; a decision
//!   event stops the action with `events_open`, so the executor's event step answers it by value
//!   first and the order is offered again when the events read shows none open.
//! - during: while a transaction runs, the action fence checks before every input whether a popup
//!   arrived since the last confirmed screen (an event id not in the baseline, or one more
//!   information window of a kind no action raises itself). Such input is never sent: the step
//!   fails `popup_interrupt`; the popup is handled as above; then the game is read: when the
//!   action's effect is provably absent (the tool's own settle reads Unchanged) it restarts from its
//!   first step (a designer is reopened and re-planned from the draft it shows), at most
//!   `RESTARTS` times; anything else is half done and its settle (the saved result read back from
//!   the game) decides, never a blind resend.
//! - after: information windows that arrived during the action are closed with their own button,
//!   so none is left on the map; what is still shown is counted (`left_open`, must be 0).
//!
//! A daily row (`[popup] day {...}` on the server log, once per game day) counts the actions,
//! interruptions, restarts, completions after a restart, failures by cause, popups closed by
//! class and windows left open.
use super::ui::{self, Clearing};
use crate::{
    error::{Error, Result},
    game,
    platform::{game_input::GameInput, Process},
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, sync::Mutex};

/// Restarts from the first step after a popup interrupted an action that left no effect.
pub(super) const RESTARTS: u32 = 2;
/// The step error a popup arriving mid-action raises (no input was sent onto it).
pub(super) const INTERRUPT: &str = "popup_interrupt";

/// Information windows no action raises itself (their arrival during an action is a popup to
/// handle, not the action's own confirmation): research and focus finished, peace summary, world
/// tension, a surrender, a special project finished or captured (vtable keys of `ui::NOTICES`).
/// A confirmation pop-up, an agency-created window and the area order's information box are an
/// action's own answer and are not watched.
const UNSOLICITED: [&str; 7] = [
    "CResearchFinishedPopUpWindow",
    "CFocusFinishedPopUpWindow",
    "CPeaceSummaryPopUpWindow",
    "CWorldTensionPopUpWindow",
    "CSurrenderedPopupWindow",
    "CSpecialProjectFinishedPopUpWindow",
    "CSpecialProjectCapturedPopUpWindow",
];

/// What stands on screen that a popup check compares: open event ids and the unsolicited
/// information windows by class.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    pub events: Vec<String>,
    pub notices: Vec<&'static str>,
}

/// What arrived over a baseline. Pure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Arrival {
    Event(Vec<String>),
    Notice(Vec<&'static str>),
}

pub(super) fn arrived(base: &Seen, now: &Seen) -> Option<Arrival> {
    let new: Vec<String> = now
        .events
        .iter()
        .filter(|e| !base.events.contains(e))
        .cloned()
        .collect();
    if !new.is_empty() {
        return Some(Arrival::Event(new));
    }
    let mut left = base.notices.clone();
    let mut more = Vec::new();
    for n in &now.notices {
        match left.iter().position(|b| b == n) {
            Some(i) => {
                left.remove(i);
            }
            None => more.push(*n),
        }
    }
    (!more.is_empty()).then_some(Arrival::Notice(more))
}

fn interrupt(a: &Arrival, step: &str) -> Error {
    let (kind, what) = match a {
        Arrival::Event(ids) => ("event", ids.join(", ")),
        Arrival::Notice(c) => ("information window", c.join(", ")),
    };
    Error::new(
        INTERRUPT,
        format!("A popup arrived during the action ({kind}: {what}); no input was sent onto it at {step}"),
    )
    .with_data(json!({"popup": kind, "what": what, "step": step}))
}

#[derive(Default)]
struct Watch {
    armed: u32,
    suspended: u32,
    base: Option<Seen>,
}
thread_local! {
    static WATCH: RefCell<Watch> = RefCell::new(Watch::default());
}

/// The popup check of the action fence (before every input). Inert outside a transaction and
/// while a popup's owner handles it.
pub(super) fn check(process: &dyn Process) -> Result<()> {
    let base = WATCH.with(|w| {
        let w = w.borrow();
        (w.armed > 0 && w.suspended == 0)
            .then(|| w.base.clone())
            .flatten()
    });
    let Some(base) = base else { return Ok(()) };
    // an unreadable screen is not a popup: the step's own read-back judges it
    let Ok(now) = sample(process) else {
        return Ok(());
    };
    match arrived(&base, &now) {
        Some(a) => Err(interrupt(&a, "an input")),
        None => Ok(()),
    }
}

/// While held, the watch sends no interrupt (a popup's owner is clicking it).
pub(super) struct Suspended(());
pub(super) fn suspend() -> Suspended {
    WATCH.with(|w| w.borrow_mut().suspended += 1);
    Suspended(())
}
impl Drop for Suspended {
    fn drop(&mut self) {
        WATCH.with(|w| {
            let mut w = w.borrow_mut();
            w.suspended = w.suspended.saturating_sub(1);
        });
    }
}

/// The screen as confirmed now is the baseline (after a clearing or a handled popup).
pub(super) fn rebaseline(process: &dyn Process) {
    let armed = WATCH.with(|w| w.borrow().armed > 0);
    if armed {
        let now = sample(process).ok();
        WATCH.with(|w| w.borrow_mut().base = now);
    }
}

struct Armed;
fn arm(base: Option<Seen>) -> Armed {
    WATCH.with(|w| {
        let mut w = w.borrow_mut();
        w.armed += 1;
        if w.armed == 1 {
            w.base = base;
        }
    });
    Armed
}
impl Drop for Armed {
    fn drop(&mut self) {
        WATCH.with(|w| {
            let mut w = w.borrow_mut();
            w.armed = w.armed.saturating_sub(1);
            if w.armed == 0 {
                w.base = None;
            }
        });
    }
}

/// The class name of an unsolicited notice key, None for an action's own window.
fn unsolicited(kind: u64) -> Option<&'static str> {
    let name = ui::notice_class(kind)?;
    UNSOLICITED.contains(&name).then_some(name)
}

pub(super) fn sample(process: &dyn Process) -> Result<Seen> {
    let events = ui::read(process, super::events::open_ids)?;
    let notices = ui::read(process, ui::notices_with_kind)?
        .into_iter()
        .filter_map(|(_, k)| unsolicited(k))
        .collect();
    Ok(Seen { events, notices })
}

/// The screen a transaction works on (the game, or a scripted one in tests).
pub(super) trait Screen {
    fn seen(&self) -> Result<Seen>;
    /// Hand every open popup to its owner: information windows and one-option news closed with
    /// their own button; `Err(events_open)` while a decision event stands (the event step's).
    fn handle(&self) -> Result<()>;
    /// Close the information windows still shown (events are left to the event step).
    fn sweep(&self) -> Result<()>;
    fn day(&self) -> Option<i32>;
}

pub(super) struct Game<'a> {
    pub process: &'a dyn Process,
    pub keys: &'a dyn GameInput,
}
impl Screen for Game<'_> {
    fn seen(&self) -> Result<Seen> {
        sample(self.process)
    }
    fn handle(&self) -> Result<()> {
        let _s = suspend();
        ui::clear_notices_for(self.process, self.keys, Clearing::Action).map(|_| ())
    }
    fn sweep(&self) -> Result<()> {
        let _s = suspend();
        if sample(self.process)?.notices.is_empty() {
            return Ok(());
        }
        ui::dismiss_notices(self.process, self.keys).map(|_| ())
    }
    fn day(&self) -> Option<i32> {
        game::clock_context(self.process)
            .ok()
            .map(|c| c.date_raw.div_euclid(24))
    }
}

/// An error that may carry a popup interruption (the `ui_action` runner's `Fail` too).
pub(super) trait Interrupted {
    fn error(&self) -> Option<&Error>;
}
impl Interrupted for Error {
    fn error(&self) -> Option<&Error> {
        Some(self)
    }
}

/// One action's popup account (merged into the day's row).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Account {
    pub interrupted: u32,
    pub restarted: u32,
    pub completed_after_restart: u32,
    pub failed_event: u32,
    pub failed_half_done: u32,
    pub closed: BTreeMap<&'static str, u32>,
    pub left_open: u32,
}

fn closed(acc: &mut Account, before: &Seen, after: &Seen) {
    let mut left = after.notices.clone();
    for n in &before.notices {
        match left.iter().position(|a| a == n) {
            Some(i) => {
                left.remove(i);
            }
            None => *acc.closed.entry(n).or_insert(0) += 1,
        }
    }
}

/// Run `attempt` (the action from its first step) as a transaction against popups. `unchanged`
/// reads the game: true only when the action's effect is provably absent (a restart is safe).
pub(super) fn transaction<T, F: Interrupted + From<Error>>(
    screen: &dyn Screen,
    mut attempt: impl FnMut() -> std::result::Result<T, F>,
    mut unchanged: impl FnMut() -> bool,
) -> (std::result::Result<T, F>, Account) {
    let _armed = arm(screen.seen().ok());
    let mut acc = Account::default();
    let mut round = 0;
    let out = loop {
        let result = attempt();
        let popup = match &result {
            Err(f) => f
                .error()
                .filter(|e| e.code == INTERRUPT)
                .map(|e| e.data.clone().unwrap_or(Value::Null)),
            Ok(_) => None,
        };
        let Some(why) = popup else {
            if round > 0 && result.is_ok() {
                acc.completed_after_restart += 1;
            }
            break result;
        };
        acc.interrupted += 1;
        let before = screen.seen().unwrap_or_default();
        let handled = screen.handle();
        closed(&mut acc, &before, &screen.seen().unwrap_or_default());
        if let Err(e) = handled {
            // a decision event stands: the event step answers it; the order is held on its cause
            acc.failed_event += 1;
            let data = json!({"interrupted_by": why, "cause": e.code});
            break Err(F::from(Error {
                data: Some(merge(e.data, data)),
                ..e
            }));
        }
        if round >= RESTARTS || !unchanged() {
            acc.failed_half_done += 1;
            break result;
        }
        round += 1;
        acc.restarted += 1;
        // the handled screen is the new confirmed baseline
        WATCH.with(|w| w.borrow_mut().base = screen.seen().ok());
    };
    let before = screen.seen().unwrap_or_default();
    let _ = screen.sweep();
    let after = screen.seen().unwrap_or_default();
    closed(&mut acc, &before, &after);
    acc.left_open = after.notices.len() as u32;
    record(screen.day(), &acc);
    (out, acc)
}

fn merge(base: Option<Value>, add: Value) -> Value {
    match (base, add) {
        (Some(Value::Object(mut a)), Value::Object(b)) => {
            a.extend(b);
            Value::Object(a)
        }
        (_, add) => add,
    }
}

#[derive(Default)]
struct Day {
    day: Option<i32>,
    actions: u32,
    acc: Account,
    /// slot-pick screen -> (selection windows opened, picks made): the target is one open a pick
    slots: BTreeMap<&'static str, (u32, u32)>,
    /// tool -> (calls, failed) this game day
    calls: BTreeMap<String, (u32, u32)>,
}
static DAY: Mutex<Day> = Mutex::new(Day {
    day: None,
    actions: 0,
    slots: BTreeMap::new(),
    calls: BTreeMap::new(),
    acc: Account {
        interrupted: 0,
        restarted: 0,
        completed_after_restart: 0,
        failed_event: 0,
        failed_half_done: 0,
        closed: BTreeMap::new(),
        left_open: 0,
    },
});

/// One action's account as its result carries it. Pure.
pub(super) fn account_json(a: &Account) -> Value {
    json!({"interrupted": a.interrupted, "restarted": a.restarted,
        "completed_after_restart": a.completed_after_restart,
        "failed": {"event_stands": a.failed_event, "half_done": a.failed_half_done},
        "closed": a.closed, "left_open": a.left_open})
}

/// The day's row as written. Pure.
pub(super) fn day_row(
    day: i32,
    actions: u32,
    a: &Account,
    slots: &BTreeMap<&'static str, (u32, u32)>,
) -> Value {
    let slots: serde_json::Map<String, Value> = slots
        .iter()
        .map(|(k, (opens, picks))| {
            let per = (*picks > 0).then(|| f64::from(*opens) / f64::from(*picks));
            (
                k.to_string(),
                json!({"opens": opens, "picks": picks, "opens_per_pick": per}),
            )
        })
        .collect();
    json!({"day": day, "actions": actions, "interrupted": a.interrupted, "restarted": a.restarted,
        "completed_after_restart": a.completed_after_restart,
        "failed": {"event_stands": a.failed_event, "half_done": a.failed_half_done},
        "closed": a.closed, "left_open": a.left_open, "slot_screens": slots})
}

/// A tool call (an [action] row) for the day's per-tool counts.
pub(super) fn note_call(tool: &str, ok: bool) {
    let mut d = DAY.lock().unwrap_or_else(|e| e.into_inner());
    let e = d.calls.entry(tool.to_string()).or_default();
    e.0 += 1;
    if !ok {
        e.1 += 1;
    }
}

/// A slot-pick screen's selection window was opened (to read its list or to pick).
pub(super) fn note_slot_open(screen: &'static str) {
    let mut d = DAY.lock().unwrap_or_else(|e| e.into_inner());
    d.slots.entry(screen).or_default().0 += 1;
}
/// A pick on a slot-pick screen was made.
pub(super) fn note_slot_pick(screen: &'static str) {
    let mut d = DAY.lock().unwrap_or_else(|e| e.into_inner());
    d.slots.entry(screen).or_default().1 += 1;
}

fn record(day: Option<i32>, a: &Account) {
    let mut d = DAY.lock().unwrap_or_else(|e| e.into_inner());
    if d.day.is_some() && day.is_some() && d.day != day {
        if let Some(prev) = d.day {
            let mut row = day_row(prev, d.actions, &d.acc, &d.slots);
            row["calls"] = json!(d
                .calls
                .iter()
                .map(|(k, (n, failed))| (k.clone(), json!({"calls": n, "failed": failed})))
                .collect::<serde_json::Map<String, Value>>());
            eprintln!("[popup] day {row}");
        }
        // slot screens opened since the row belong to the new day's count
        let slots = std::mem::take(&mut d.slots);
        *d = Day::default();
        d.slots = slots;
    }
    if day.is_some() {
        d.day = day;
    }
    d.actions += 1;
    d.acc.interrupted += a.interrupted;
    d.acc.restarted += a.restarted;
    d.acc.completed_after_restart += a.completed_after_restart;
    d.acc.failed_event += a.failed_event;
    d.acc.failed_half_done += a.failed_half_done;
    for (k, n) in &a.closed {
        *d.acc.closed.entry(k).or_insert(0) += n;
    }
    // windows left open: the last action's count stands for the day (a later action closes them)
    d.acc.left_open = a.left_open;
}

#[cfg(test)]
#[path = "popup_tests.rs"]
mod tests;
