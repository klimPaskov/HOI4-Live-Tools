//! The module lane for orders: an order the in-process module serves (research, production lines, construction,
//! decisions, event answers, an army's moves, detach, assign, plan and create orders, training lines, a wing's mission
//! or rebase) runs beside the shared input controller (`Control`), never behind it and never refused
//! because an input order holds it. An input order holds `Control` for its whole UI run (seconds); a module post
//! needs none of what that lock guards (the keys, the window, the cursor), only:
//! - the lease and the campaign identity: the copy `Control` publishes each time it is let go (`Mirror`, the clock
//!   lane's): the lease and the epoch change only inside `Control`, so the copy is the last word on them;
//! - a fresh read of the game's clock context checked against that copy (nothing persisted is written here);
//! - the game journal's receipts: a shared handle with its own short lock (`GameJournal::share`).
//!
//! The order runs the same code as through `Control` with `lane` set: its input checks refuse before anything is
//! sent. An order that needs input before its intent is written (no module route, the module refusing to build the
//! post) stands aside and goes through `Control` as before. One whose module answered "the mouse" after its intent was
//! written (nothing posted) answers `module_declined` and the family stands aside for a while, so the next one goes
//! through `Control`. A retry of a known request id goes through `Control` (it settles there), except a picture's
//! look at a `Posted` order: that only reads and settles, so it runs here, beside an input order's UI run.
use super::clock_lane::Mirror;
use super::{Guard, MacClock};
use crate::{
    actions::{Epoch, State},
    error::{Error, Result},
    game::{self, ClockContext},
    input_lease::InputAuthority,
    platform::Process,
};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The code an input step answers inside the lane (never sent to the game, never answered to a caller).
const NEEDS_INPUT: &str = "lane_needs_input";
/// After a module "mouse" answer the family goes through `Control` for this long.
const DECLINED_FOR: Duration = Duration::from_secs(60);

pub(super) fn needs_input() -> Error {
    Error::new(
        NEEDS_INPUT,
        "the module lane sends no input: this order goes through the input controller",
    )
}

/// The campaign identity a call observes: `Control`'s guard, or the lane's copy of it.
pub(super) trait Observe {
    fn observe_context(&mut self, process: &dyn Process) -> Result<ClockContext>;
    fn epoch(&self) -> Epoch;
    fn observe(&mut self, process: &dyn Process) -> Result<State> {
        let c = self.observe_context(process)?;
        Ok(State {
            epoch: self.epoch(),
            paused: c.paused,
            speed: c.speed,
        })
    }
}
impl Observe for Guard {
    fn observe_context(&mut self, process: &dyn Process) -> Result<ClockContext> {
        Guard::observe_context(self, process)
    }
    fn epoch(&self) -> Epoch {
        self.epoch.clone()
    }
}

/// The lane's guard: the copy, checked against a fresh clock read (torn reads retried as the guard does).
pub(super) struct LaneGuard(pub Mirror);
impl Observe for LaneGuard {
    fn observe_context(&mut self, process: &dyn Process) -> Result<ClockContext> {
        let mut retries = 0;
        let c = loop {
            match game::clock_context(process) {
                Err(e) if e.code == "torn_read" && retries < 3 => {
                    retries += 1;
                    crate::phase::sleep(Duration::from_millis(2));
                }
                r => break r?,
            }
        };
        self.0.check(process.identity(), &c)?;
        Ok(c)
    }
    fn epoch(&self) -> Epoch {
        self.0.epoch.clone()
    }
}

/// What an order call gets of the controller: through `Control` (`lane` false) or the lane's copies.
pub(super) struct Ctl<'a> {
    pub guard: &'a mut dyn Observe,
    pub authority: &'a InputAuthority,
    pub actions: &'a mut super::journal::GameJournal,
    pub lane: bool,
}

/// The module family an order is served by, for the tools the lane takes (None: never the lane).
pub(super) fn family(name: &str, args: &Map<String, Value>) -> Option<&'static str> {
    if args.get("request_id").is_none() || args.get("lease_token").is_none() {
        return None;
    }
    Some(match name {
        "hoi4_research_start" => "research",
        // setting a line's factories: family production; adding one: production2 (a sole or named design)
        "hoi4_production_set" => "production",
        "hoi4_production_add" => "production2",
        "hoi4_construction_add" => "construction",
        "hoi4_decision_take" => "decisions",
        "hoi4_event_choose" => "events",
        // the divisions' move commands (family move); its input steps stand aside to the controller
        "hoi4_army_move" => "move",
        // the army orders by the units and orders commands: detach, assign (units), the plan bar (orders)
        "hoi4_army_detach" | "hoi4_army_assign" => "units",
        "hoi4_army_plan" => "orders",
        // a new army of a state's unassigned divisions (units.new_army); absorb_existing stands aside (the mouse path)
        "hoi4_army_create" => "units",
        // the training lines of a template's queue (family training); the mouse path stands aside
        "hoi4_train" => "training",
        // a wing's mission or rebase by the air family's commands; a mouse fallback stands aside or ends mouse_declined
        "hoi4_air_mission" | "hoi4_air_rebase" => "air",
        _ => return None,
    })
}

static DECLINED: Mutex<Option<HashMap<&'static str, Instant>>> = Mutex::new(None);
fn declined(family: &'static str) -> bool {
    DECLINED
        .lock()
        .ok()
        .and_then(|m| m.as_ref().and_then(|m| m.get(family).copied()))
        .is_some_and(|t| t.elapsed() < DECLINED_FOR)
}
fn decline(family: &'static str) {
    if let Ok(mut m) = DECLINED.lock() {
        m.get_or_insert_with(HashMap::new)
            .insert(family, Instant::now());
    }
}

/// Counts of the lane, for the run's rows.
static SERVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ASIDE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) fn stats() -> Value {
    use std::sync::atomic::Ordering::Relaxed;
    serde_json::json!({"served": SERVED.load(Relaxed), "stood_aside": ASIDE.load(Relaxed)})
}

thread_local! {
    /// The last call on this thread was answered by the lane (for its [action] row).
    static ANSWERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether the last call on this thread was answered by the lane; clears the mark.
pub(super) fn take_answered() -> bool {
    ANSWERED.with(|a| a.replace(false))
}

/// The copy of the controller the lane may act on: None while `Control` was never let go, the guard stands aside
/// (quarantined, a test session), or the token is not the lease's.
pub(super) fn mirror_for(
    lane: &super::clock_lane::Lane,
    args: &Map<String, Value>,
) -> Option<Mirror> {
    let token = args.get("lease_token")?.as_str()?;
    let mirror = lane.mirror.lock().ok()?.clone()?;
    (!mirror.stand_aside && mirror.lease.authorize(token, &mirror.epoch).is_ok()).then_some(mirror)
}

/// Whether the lane will try this call (decided before any screen preparation, which the lane never does).
pub(super) fn eligible(clock: &MacClock, name: &str, args: &Map<String, Value>) -> bool {
    let Some(family) = family(name, args) else {
        return false;
    };
    let id = args.get("request_id").and_then(Value::as_str);
    let known = id.is_some_and(|id| clock.receipts.receipt_exists(id));
    // a later look at a posted order reads and settles, never sends: it goes beside an input order too
    if known {
        return look(clock, id)
            && !clock.receipts.blocked()
            && mirror_for(&clock.lane, args).is_some();
    }
    !declined(family) && !clock.receipts.blocked() && mirror_for(&clock.lane, args).is_some()
}

/// Whether this call is a picture's look at a `Posted` order (crate::image::VerdictMode Early, Judge or Final): the
/// journal settles such a receipt by one read and never dispatches it again.
fn look(clock: &MacClock, id: Option<&str>) -> bool {
    use crate::image::VerdictMode as M;
    matches!(crate::image::verdict_mode(), M::Early | M::Judge | M::Final)
        && id.is_some_and(|id| clock.receipts.posted(id).is_some())
}

/// The order through the lane: None = go through `Control` (nothing was sent and nothing journaled).
pub(super) fn run(
    clock: &MacClock,
    process: &(dyn Process + Send + Sync),
    name: &str,
    args: &Map<String, Value>,
    call: impl FnOnce(
        &MacClock,
        &(dyn Process + Send + Sync),
        &str,
        &Map<String, Value>,
        Ctl<'_>,
    ) -> Result<Value>,
) -> Option<Result<Value>> {
    use std::sync::atomic::Ordering::Relaxed;
    let family = family(name, args)?;
    let aside = || {
        ASIDE.fetch_add(1, Relaxed);
        None
    };
    if !eligible(clock, name, args) || clock.daily.input_check().is_err() {
        return aside();
    }
    let Some(mirror) = mirror_for(&clock.lane, args) else {
        return aside();
    };
    let id = args.get("request_id").and_then(Value::as_str)?;
    let looking = look(clock, Some(id));
    let authority = InputAuthority::from_view(&mirror.lease);
    let mut guard = LaneGuard(mirror);
    let mut actions = clock.receipts.share();
    let answer = call(
        clock,
        process,
        name,
        args,
        Ctl {
            guard: &mut guard,
            authority: &authority,
            actions: &mut actions,
            lane: true,
        },
    );
    match answer {
        Err(e) if e.code == NEEDS_INPUT && (looking || !clock.receipts.receipt_exists(id)) => {
            aside()
        }
        Err(e) if e.code == NEEDS_INPUT => {
            // the module answered "the mouse" after the intent was written: nothing was posted (Routed::Gui is
            // answered only then), the receipt closed by its read-back; the family goes through `Control` a while
            decline(family);
            ANSWERED.with(|a| a.set(true));
            Some(Err(Error::new(
                "module_declined",
                format!(
                    "the in-process module did not take this {family} order and nothing was sent; send it again with a \
                     new request_id (it goes by input for the next {} s)",
                    DECLINED_FOR.as_secs()
                ),
            )))
        }
        other => {
            SERVED.fetch_add(1, Relaxed);
            ANSWERED.with(|a| a.set(true));
            Some(other)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn the_lane_takes_module_orders_with_a_request_and_a_lease_only() {
        let order = args(json!({"technology": "x", "request_id": "r", "lease_token": "t"}));
        assert_eq!(family("hoi4_research_start", &order), Some("research"));
        assert_eq!(family("hoi4_production_set", &order), Some("production"));
        assert_eq!(family("hoi4_production_add", &order), Some("production2"));
        assert_eq!(
            family("hoi4_construction_add", &order),
            Some("construction")
        );
        assert_eq!(family("hoi4_decision_take", &order), Some("decisions"));
        assert_eq!(family("hoi4_event_choose", &order), Some("events"));
        // input-only tools and reads never
        assert_eq!(family("hoi4_officer_corps", &order), None);
        assert_eq!(family("hoi4_army_front", &order), None);
        // an army's move commands run beside an input order's UI run
        assert_eq!(family("hoi4_army_move", &order), Some("move"));
        assert_eq!(family("hoi4_army_assign", &order), Some("units"));
        assert_eq!(family("hoi4_army_detach", &order), Some("units"));
        assert_eq!(family("hoi4_army_plan", &order), Some("orders"));
        // the in-process tools that queued for the shared input behind screen-driven orders (a recorded war: train
        // input_busy after 8,001 ms, army_create 7,157 ms): a route on the lane, never the controller's queue
        assert_eq!(family("hoi4_train", &order), Some("training"));
        assert_eq!(family("hoi4_army_create", &order), Some("units"));
        assert_eq!(family("hoi4_air_mission", &order), Some("air"));
        assert_eq!(family("hoi4_air_rebase", &order), Some("air"));
        assert_eq!(family("hoi4_air_wing_create", &order), None);
        assert_eq!(
            family("hoi4_research_start", &args(json!({"technology": "x"}))),
            None
        );
        assert_eq!(family("hoi4_train", &args(json!({"template": "x"}))), None);
    }

    /// A recorded war bed's burst: an input order (the officer corps) took the controller and held it 6,974 ms; in the
    /// next 160 ms ten orders came and every one was refused input_busy (two of them the army-group fronts). Replayed
    /// in the recorded arrival order, each order entering the queue before the next is sent (a barrier on the queue's
    /// own count, no sleeps): the module's kinds take no controller, every input order waits and is served in order
    /// of priority then arrival, none refused.
    #[test]
    fn the_recorded_burst_is_served_in_priority_order_and_none_refused() {
        use crate::controller_queue::{Gate, Priority};
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        use std::sync::{Arc, Mutex};
        // the tools in their recorded arrival order (7 ms to 157 ms after the holder took the controller)
        const BURST: [&str; 10] = [
            "hoi4_train",
            "hoi4_decision_take",
            "hoi4_decision_take",
            "hoi4_army_merge",
            "hoi4_army_merge",
            "hoi4_army_front",
            "hoi4_decision_take",
            "hoi4_decision_take",
            "hoi4_army_front",
            "hoi4_research_start",
        ];
        // the recorded hold fits in every waiting order's default wait: none of them is refused for it
        const HELD: Duration = Duration::from_millis(6974);
        assert!(HELD < Priority::Urgent.default_wait());
        let gate = Arc::new(Gate::new());
        let control = Arc::new(Mutex::new(Vec::<(&'static str, bool)>::new()));
        let released = Arc::new(AtomicBool::new(false));
        let mut lane = Vec::new();
        let order = args(json!({"request_id": "r", "lease_token": "t"}));
        let holder = gate
            .hold(
                &control,
                "hoi4_officer_corps",
                Priority::Economy,
                Instant::now() + HELD,
            )
            .unwrap();
        let mut joins = Vec::new();
        for tool in BURST {
            if family(tool, &order).is_some() {
                // the module lane: served at once, beside the holder
                lane.push(tool);
                continue;
            }
            let queued = gate.waiting();
            let (g, c, r) = (gate.clone(), control.clone(), released.clone());
            joins.push(std::thread::spawn(move || {
                let p = Priority::of_tool(tool);
                let mut held = g.hold(&c, tool, p, Instant::now() + p.default_wait())?;
                let during = !r.load(Relaxed);
                held.push((tool, during));
                Ok::<(), crate::error::Error>(())
            }));
            // the barrier: this order is in the queue before the next one arrives
            while gate.waiting() == queued {
                std::thread::yield_now();
            }
        }
        released.store(true, Relaxed);
        drop(holder);
        for j in joins {
            j.join().unwrap().unwrap();
        }
        // the train order is served by the lane beside the holder: never input_busy while the lane is free
        assert_eq!(lane.len(), 6, "{lane:?}");
        assert!(lane.iter().all(|t| matches!(
            *t,
            "hoi4_train" | "hoi4_decision_take" | "hoi4_research_start"
        )));
        let served = control.lock().unwrap().clone();
        // every input order served after the holder let go, unit orders in arrival order (all urgent)
        assert_eq!(
            served.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
            vec![
                "hoi4_army_merge",
                "hoi4_army_merge",
                "hoi4_army_front",
                "hoi4_army_front"
            ]
        );
        assert!(served.iter().all(|(_, during)| !during), "{served:?}");
    }

    #[test]
    fn a_declined_family_stands_aside_for_a_while() {
        assert!(!declined("lane_test_family"));
        decline("lane_test_family");
        assert!(declined("lane_test_family"));
        assert!(!declined("lane_test_other"));
    }
}
