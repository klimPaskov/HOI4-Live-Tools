//! Scripted popups at every step of a template edit and a trait assignment.
use super::*;
use std::cell::{Cell, RefCell};

/// A scripted game screen: popups that stand, the saved state an action changes, and whether a
/// decision event (no answer yet) stands.
#[derive(Default)]
struct Script {
    shown: RefCell<Seen>,
    decision: Cell<bool>,
    handled: Cell<u32>,
}
impl Screen for Script {
    fn seen(&self) -> Result<Seen> {
        Ok(self.shown.borrow().clone())
    }
    fn handle(&self) -> Result<()> {
        self.handled.set(self.handled.get() + 1);
        // information windows close with their own button; a decision event stays for its lane
        self.shown.borrow_mut().notices.clear();
        if self.decision.get() {
            let open = self.shown.borrow().events.clone();
            return Err(Error::events_open(&open, "Answer the open event(s) first"));
        }
        self.shown.borrow_mut().events.clear();
        Ok(())
    }
    fn sweep(&self) -> Result<()> {
        self.shown.borrow_mut().notices.clear();
        Ok(())
    }
    fn day(&self) -> Option<i32> {
        None
    }
}

const TEMPLATE_STEPS: [&str; 5] = ["open designer", "change slots", "priority", "name", "save"];
const TRAIT_STEPS: [&str; 4] = ["select army", "open leader", "open trait tree", "assign"];

/// Run `steps` (the last one commits) with a popup arriving before step `at` in the first attempt.
fn run(
    steps: &[&str],
    at: usize,
    popup: Arrival,
    decision: bool,
) -> (std::result::Result<u32, Error>, Account, bool, u32) {
    let screen = Script::default();
    screen.decision.set(decision);
    let saved = Cell::new(false);
    let attempts = Cell::new(0u32);
    let (out, acc) = transaction(
        &screen,
        || {
            attempts.set(attempts.get() + 1);
            for (i, _) in steps.iter().enumerate() {
                if attempts.get() == 1 && i == at {
                    match &popup {
                        Arrival::Event(ids) => screen.shown.borrow_mut().events.extend(ids.clone()),
                        Arrival::Notice(n) => screen.shown.borrow_mut().notices.extend(n.clone()),
                    }
                }
                // the fence's check before the step's input: what arrived over the baseline
                if let Some(a) = arrived(&Seen::default(), &screen.shown.borrow()) {
                    return Err(interrupt(&a, steps[i]));
                }
                if i + 1 == steps.len() {
                    saved.set(true);
                }
            }
            Ok(attempts.get())
        },
        || !saved.get(),
    );
    (out, acc, saved.get(), attempts.get())
}

fn focus() -> Arrival {
    Arrival::Notice(vec!["CFocusFinishedPopUpWindow"])
}

#[test]
fn an_information_window_at_any_step_of_a_template_edit_or_trait_closes_and_the_action_completes() {
    for steps in [&TEMPLATE_STEPS[..], &TRAIT_STEPS[..]] {
        for at in 0..steps.len() {
            let (out, acc, saved, attempts) = run(steps, at, focus(), false);
            assert_eq!(out.ok(), Some(2), "{steps:?} popup before {}", steps[at]);
            assert!(saved, "the saved result is there");
            assert_eq!(attempts, 2, "restarted once from the first step");
            assert_eq!(
                (acc.interrupted, acc.restarted, acc.completed_after_restart),
                (1, 1, 1)
            );
            assert_eq!(acc.closed.get("CFocusFinishedPopUpWindow"), Some(&1));
            assert_eq!(acc.left_open, 0, "no window is left on the map");
        }
    }
}

#[test]
fn a_one_option_news_event_mid_action_is_acknowledged_and_the_action_restarts() {
    let (out, acc, saved, _) = run(
        &TEMPLATE_STEPS,
        2,
        Arrival::Event(vec!["news.204".into()]),
        false,
    );
    assert!(out.is_ok() && saved);
    assert_eq!(acc.restarted, 1);
}

#[test]
fn a_decision_event_mid_action_stops_it_unsent_with_its_cause_for_the_event_step() {
    for steps in [&TEMPLATE_STEPS[..], &TRAIT_STEPS[..]] {
        for at in 0..steps.len() {
            let (out, acc, saved, attempts) =
                run(steps, at, Arrival::Event(vec!["germany.14".into()]), true);
            let e = out.unwrap_err();
            assert_eq!(
                e.code, "events_open",
                "held on its cause, the planner re-offers it when the events read shows none"
            );
            assert_eq!(
                e.data.as_ref().unwrap()["interrupted_by"]["step"],
                json!(steps[at])
            );
            assert!(!saved, "never half done");
            assert_eq!(attempts, 1, "no input onto the event");
            assert_eq!(acc.failed_event, 1);
        }
    }
}

#[test]
fn a_popup_after_the_effect_is_in_the_game_is_never_restarted_blindly() {
    // the commit landed, then the check before a closing input met a popup: settle decides
    let screen = Script::default();
    let attempts = Cell::new(0);
    let (out, acc): (std::result::Result<(), Error>, _) = transaction(
        &screen,
        || {
            attempts.set(attempts.get() + 1);
            Err(interrupt(&focus(), "close designer"))
        },
        || false,
    );
    assert_eq!(out.unwrap_err().code, INTERRUPT);
    assert_eq!(
        (attempts.get(), acc.failed_half_done, acc.restarted),
        (1, 1, 0)
    );
}

#[test]
fn restarts_are_bounded() {
    let screen = Script::default();
    let attempts = Cell::new(0);
    let (out, acc): (std::result::Result<(), Error>, _) = transaction(
        &screen,
        || {
            attempts.set(attempts.get() + 1);
            Err(interrupt(&focus(), "save"))
        },
        || true,
    );
    assert!(out.is_err());
    assert_eq!(attempts.get(), RESTARTS + 1);
    assert_eq!(acc.failed_half_done, 1);
}

#[test]
fn arrival_compares_against_the_confirmed_screen() {
    let base = Seen {
        events: vec!["a.1".into()],
        notices: vec!["CFocusFinishedPopUpWindow"],
    };
    assert_eq!(
        arrived(&base, &base),
        None,
        "what stood before is not an interruption"
    );
    let mut now = base.clone();
    now.notices.push("CFocusFinishedPopUpWindow");
    assert_eq!(
        arrived(&base, &now),
        Some(Arrival::Notice(vec!["CFocusFinishedPopUpWindow"]))
    );
    now.events.push("b.2".into());
    assert_eq!(
        arrived(&base, &now),
        Some(Arrival::Event(vec!["b.2".into()]))
    );
}

#[test]
fn the_day_row_counts_what_an_audit_needs() {
    let mut a = Account {
        interrupted: 2,
        restarted: 1,
        completed_after_restart: 1,
        failed_event: 1,
        ..Default::default()
    };
    a.closed.insert("CFocusFinishedPopUpWindow", 1);
    let mut slots = BTreeMap::new();
    slots.insert("politics", (3u32, 1u32));
    let row = day_row(5, 7, &a, &slots);
    assert_eq!(row["slot_screens"]["politics"]["opens_per_pick"], 3.0);
    assert_eq!(row["actions"], 7);
    assert_eq!(row["failed"]["event_stands"], 1);
    assert_eq!(row["left_open"], 0);
    assert_eq!(row["closed"]["CFocusFinishedPopUpWindow"], 1);
}
