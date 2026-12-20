//! no event window is left open. Built from the records of bu193fd
//! (country_capitulated.0 held after two refusals while the Dock's window covered the display;
//! germany.55 under DOD_yugoslavia.32), bu193fa (germany.55 under DOD_yugoslavia.32) and film179
//! (GER_inner_circle.01 and AUS_political_events.59 each refused naming the other).
use super::*;
use std::cell::RefCell;

const START: GameHour = 1_000_000;

fn sig(event: &str, option: u64) -> String {
    format!(
        "hoi4_event_choose {}",
        json!({"event": event, "option": option})
    )
}

/// The Dock's refusal as the tool words it (bu193fd mcp.stderr), with the transient mark.
const DOCK: &str = "Window 11 owned by PID 440 at level 20 covers the pointer target \
                    (transient: the Dock's window, shown while the hidden Dock is revealed; it \
                    hides by itself)";

/// A game with open event windows in list order: an answer to an event under another open
/// window is refused `event_covered` naming the windows over it (the tool's words); the first
/// `occluded` answers are refused `input_point_occluded` by the Dock; any other answer closes
/// its window. Every other order is taken.
struct Stack {
    open: RefCell<Vec<Value>>,
    over: Vec<(&'static str, &'static str)>,
    occluded: RefCell<u32>,
    answers: RefCell<Vec<String>>,
}

impl Stack {
    fn new(open: Value, over: Vec<(&'static str, &'static str)>) -> Self {
        Stack {
            open: RefCell::new(open.as_array().cloned().unwrap_or_default()),
            over,
            occluded: RefCell::new(0),
            answers: RefCell::new(Vec::new()),
        }
    }
    fn open_ids(&self) -> Vec<String> {
        self.open
            .borrow()
            .iter()
            .map(|e| text(&e["event"]).to_string())
            .collect()
    }
}

impl Tools for Stack {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        match name {
            "hoi4_events" => Ok(json!({"events": self.open.borrow().clone()})),
            "hoi4_event_choose" => {
                let event = text(&args["event"]).to_string();
                self.answers
                    .borrow_mut()
                    .push(format!("{event} {}", args["option"]));
                if *self.occluded.borrow() > 0 {
                    *self.occluded.borrow_mut() -= 1;
                    return Err(Error::new("input_point_occluded", DOCK));
                }
                let open = self.open_ids();
                let over: Vec<&str> = self
                    .over
                    .iter()
                    .filter(|(o, u)| *u == event && open.iter().any(|k| k == o))
                    .map(|(o, _)| *o)
                    .collect();
                if !over.is_empty() {
                    return Err(Error::new(
                        "event_covered",
                        format!(
                            "Event {event} did not take the click; open over it: {} (answer one \
                             of those, then this one)",
                            over.join(", ")
                        ),
                    ));
                }
                self.open
                    .borrow_mut()
                    .retain(|e| e["event"] != json!(event));
                Ok(json!({"receipt": {"status": "Verified"}}))
            }
            _ if args.get("request_id").is_some() => Ok(json!({"receipt": {"status": "Verified"}})),
            _ => Ok(json!({})),
        }
    }
}

fn germany_55() -> Value {
    json!({"event": "germany.55", "options": ["Set up Bohemia and Slovakia both as puppets",
        "Set up Slovakia as a puppet state.", "Partition Czechoslovakia with Hungary.",
        "All of Czechoslovakia belongs to the Reich!"],
        "option_keys": ["germany.55.e", "germany.55.a", "germany.55.b", "germany.55.c"]})
}

fn dod_32() -> Value {
    json!({"event": "DOD_yugoslavia.32", "options": ["Put the squeeze on him.",
        "We have other plans."], "option_keys": ["DOD_yugoslavia.32.a", "DOD_yugoslavia.32.b"]})
}

/// bu193fd's own event rule for germany.55 (plan.json, ev_czech_split) and patience.
fn film_plan() -> Value {
    json!({"auto_events": true, "wait_events_days": 3, "event_rules": [
        {"event": "germany.55", "id": "ev_czech_split", "option_name": "germany.55.a",
         "fallback_option_name": "germany.55.e"}]})
}

#[test]
fn bu193fd_the_window_over_the_planned_answer_is_answered_first_in_the_same_tick() {
    // bu193fd 1939.02.08-21: germany.55 (the plan's rule: .a) lay under DOD_yugoslavia.32 (no
    // rule, waiting out the model's three days); the refused answer named DOD and the next tick
    // came after the game's 13-day timeout had closed both with option 0 (Bohemia a puppet
    // against the plan)
    let tools = Stack::new(
        json!([germany_55(), dod_32()]),
        vec![("DOD_yugoslavia.32", "germany.55")],
    );
    let plan = film_plan();
    let mut state = State::default();
    let step = tick(&mut state, &tools, &plan, "l", START).unwrap();
    assert!(
        matches!(&step, Tick::Acted(s) if s.contains("event germany.55 option 1")
            && s.contains("event_covered")),
        "{step:?}"
    );
    assert_eq!(
        *tools.answers.borrow(),
        ["germany.55 1", "DOD_yugoslavia.32 0"],
        "the front window went in the same tick"
    );
    let more = std::mem::take(&mut state.sched.more);
    assert!(
        more.iter().any(
            |l| l.contains("DOD_yugoslavia.32 option 0 (it lies over germany.55")
                && l.contains("true")
        ),
        "{more:?}"
    );
    // the next tick (the next game hour): the uncovered planned answer goes, not held
    let step = tick(&mut state, &tools, &plan, "l", START + 1).unwrap();
    assert!(
        matches!(&step, Tick::Acted(s) if s.starts_with("event germany.55 option 1")
            && s.contains("true")),
        "{step:?}"
    );
    assert!(tools.open_ids().is_empty());
    assert!(state.gave_up.is_empty(), "{:?}", state.gave_up);
}

#[test]
fn bu193fa_an_event_named_over_another_goes_first_on_the_next_tick_too() {
    // bu193fa: germany.55 refused event_covered 1939.02.10; DOD_yugoslavia.32 went only when its
    // own three days were out (02.13), germany.55 after it: 7.7 days open. A ledger that already
    // holds the covered refusal puts DOD first at once, whatever its patience.
    let tools = Stack::new(
        json!([germany_55(), dod_32()]),
        vec![("DOD_yugoslavia.32", "germany.55")],
    );
    let mut state = State::default();
    state.seen.insert("germany.55".into(), START);
    state.seen.insert("DOD_yugoslavia.32".into(), START);
    state.failures.insert(sig("germany.55", 1), vec![START]);
    state.failed_run.insert(
        sig("germany.55", 1),
        (
            1,
            "event_covered: Event germany.55 did not take the click; open over it: \
             DOD_yugoslavia.32 (answer one of those, then this one)"
                .into(),
        ),
    );
    let step = tick(&mut state, &tools, &film_plan(), "l", START + 2).unwrap();
    assert!(
        matches!(&step, Tick::Acted(s) if s.starts_with("event DOD_yugoslavia.32 option 0")
            && s.contains("it lies over germany.55")),
        "{step:?}"
    );
}

#[test]
fn bu193fd_a_dock_refusal_never_holds_an_event_answer() {
    // bu193fd 1939.01.25-02.07: country_capitulated.0 (no rule) was refused twice by the Dock's
    // window and then 'skipped: not taken 2 times in a row ... not sent unchanged' until the game
    // closed it; the player was woken with order_given_up
    let event = json!([{"event": "country_capitulated.0",
        "options": ["a", "b", "c"]}]);
    let tools = Stack::new(event, vec![]);
    *tools.occluded.borrow_mut() = 3;
    let plan = film_plan();
    let mut state = State {
        wall: Some(0),
        ..State::default()
    };
    assert!(matches!(
        tick(&mut state, &tools, &plan, "l", START).unwrap(),
        Tick::Waiting { new: true, .. }
    ));
    let mut hour = START + 3 * DAY + 1;
    let mut outs = Vec::new();
    // one game hour per 4 real seconds (about speed 5's pace of ticks): a probe every 10 s
    while tools.open_ids().len() == 1 && hour < START + 5 * DAY {
        state.wall = Some(state.wall.unwrap_or(0) + 4);
        if let Tick::Acted(s) = tick(&mut state, &tools, &plan, "l", hour).unwrap() {
            outs.push(s);
        }
        hour += 1;
    }
    assert!(state.cover.is_none(), "the episode ended with the answer");
    assert!(state.failed_run.is_empty() && state.failures.is_empty());
    assert!(tools.open_ids().is_empty(), "{outs:?}");
    assert_eq!(
        tools.answers.borrow().len(),
        4,
        "three refused, the fourth took"
    );
    assert!(
        hour <= START + 3 * DAY + 1 + DAY,
        "answered within a game day of the first refusal (hour {hour})"
    );
    assert!(
        !outs.iter().any(|s| s.contains("not taken")),
        "never held as unchanged: {outs:?}"
    );
    assert!(
        !state
            .gave_up
            .iter()
            .any(|g| g["rule"] == "unchanged" || g["rule"] == "ledger"),
        "{:?}",
        state.gave_up
    );
}

#[test]
fn the_event_stack_comes_from_the_refusals_words() {
    let open: Vec<String> = ["germany.55", "DOD_yugoslavia.32", "lar_operative_event.6"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut failed = HashMap::new();
    failed.insert(
        sig("germany.55", 1),
        (
            1,
            "event_covered: Event germany.55 did not take the click; open over it: \
             DOD_yugoslavia.32, lar_operative_event.6 (answer one of those, then this one)"
                .to_string(),
        ),
    );
    let stack = event_stack(&open, &failed);
    assert_eq!(stack.covered, HashSet::from(["germany.55".to_string()]));
    assert_eq!(
        stack.lies_over.get("DOD_yugoslavia.32").map(String::as_str),
        Some("germany.55")
    );
    assert_eq!(
        stack
            .lies_over
            .get("lar_operative_event.6")
            .map(String::as_str),
        Some("germany.55")
    );
    // the front windows first (listed last first), the refused one last
    assert_eq!(stack.order, [2, 1, 0]);
    // film179 1938.01: two windows each refused naming the other: neither is put in front of
    // the other (no ping-pong); both stay covered and are woken through event_stuck
    let open: Vec<String> = ["GER_inner_circle.01", "AUS_political_events.59"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut failed = HashMap::new();
    failed.insert(
        sig("GER_inner_circle.01", 0),
        (1, "event_covered: An option of AUS_political_events.59 lies on the same spot as this option of GER_inner_circle.01; answer AUS_political_events.59 first".to_string()),
    );
    failed.insert(
        sig("AUS_political_events.59", 0),
        (1, "event_covered: An option of GER_inner_circle.01 lies on the same spot as this option of AUS_political_events.59; answer GER_inner_circle.01 first".to_string()),
    );
    let stack = event_stack(&open, &failed);
    assert_eq!(stack.covered.len(), 2);
    assert!(stack.lies_over.is_empty());
    // an id is named exactly: news.6 is not news.60
    let open: Vec<String> = ["news.6", "news.60", "x.1"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let named = named_events(
        "event_covered: open over it: news.60 (answer it)",
        &open,
        "x.1",
    );
    assert_eq!(named, [&"news.60".to_string()]);
}

#[test]
fn an_event_open_two_days_with_its_answer_refused_wakes_the_player_once() {
    let open = vec!["country_capitulated.0".to_string()];
    let mut state = State::default();
    state.seen.insert(open[0].clone(), START);
    state.failed_run.insert(
        sig("country_capitulated.0", 0),
        (2, format!("input_point_occluded: {DOCK}")),
    );
    let stack = event_stack(&open, &state.failed_run);
    event_stuck(&mut state, &open, &stack, START + EVENT_STUCK_DAYS * DAY);
    assert!(state.gave_up.is_empty());
    event_stuck(
        &mut state,
        &open,
        &stack,
        START + EVENT_STUCK_DAYS * DAY + 1,
    );
    event_stuck(&mut state, &open, &stack, START + 5 * DAY);
    assert_eq!(state.gave_up.len(), 1, "{:?}", state.gave_up);
    assert_eq!(state.gave_up[0]["rule"], "event_stuck");
    assert!(state.gave_up[0]["message"]
        .as_str()
        .unwrap()
        .contains("input_point_occluded"));
    // closed: forgotten, so the same event opening again later is told again
    event_stuck(&mut state, &[], &EventStack::default(), START + 6 * DAY);
    assert!(!state.done.keys().any(|k| k.starts_with("evstuck ")));
    // an event only waiting out the model's patience (nothing refused) wakes nobody
    let mut state = State::default();
    state.seen.insert(open[0].clone(), START);
    event_stuck(&mut state, &open, &EventStack::default(), START + 10 * DAY);
    assert!(state.gave_up.is_empty());
}

#[test]
fn a_covered_event_answer_is_never_given_up_and_any_failed_answer_rests_a_day_at_most() {
    let s = sig("germany.55", 1);
    let fail = |state: &mut State, n: u32, cause: &str| {
        state.failures.insert(s.clone(), vec![START]);
        state.failed_run.insert(s.clone(), (n, cause.to_string()));
        state.failed_cost.insert(s.clone(), 7);
    };
    for cause in [
        format!("input_point_occluded: {DOCK}"),
        "event_covered: Event germany.55 did not take the click; open over it: x.1".to_string(),
    ] {
        let mut state = State::default();
        fail(&mut state, GIVE_UP_AFTER + 2, &cause);
        state.clock = START + EVENT_WAR_REST;
        assert_eq!(state.backing_off(&s), None, "{cause}");
    }
    // a failure of the answer itself, given up: a game day at most in peace
    let mut state = State::default();
    fail(
        &mut state,
        GIVE_UP_AFTER,
        "input_readback_failed: event answered: expected game change not observed",
    );
    state.clock = START + DAY - 1;
    assert!(state.backing_off(&s).is_some());
    state.clock = START + DAY;
    assert_eq!(state.backing_off(&s), None);
    // a covered click is a passing failure: no refusal hold, no learned fact
    assert!(passing_failure("event_covered: x"));
    assert!(passing_failure("input_point_occluded: y"));
    assert!(!covered_click("input_readback_failed: z"));
}

#[test]
fn a_dock_episode_defers_every_input_order_without_a_failure_and_ends_with_a_probe() {
    // live 193, sa203a 20:06:27-20:07:28: the revealed Dock refused trains, decisions lists and an
    // air wing alike for about 61 s
    struct Dock(RefCell<u32>, RefCell<u32>);
    impl Tools for Dock {
        fn call(&self, _: &str, _: &Value) -> Result<Value> {
            *self.1.borrow_mut() += 1;
            if *self.0.borrow() > 0 {
                *self.0.borrow_mut() -= 1;
                return Err(Error::new("input_point_occluded", DOCK));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    let tools = Dock(RefCell::new(3), RefCell::new(0));
    let mut state = State {
        clock: START,
        wall: Some(100),
        ..State::default()
    };
    let mut lines = Vec::new();
    for second in (100..200).step_by(2) {
        state.wall = Some(second);
        let (ok, why) = state
            .act(
                &tools,
                "l",
                "hoi4_army_create",
                json!({"state_id": 559}),
                "t",
            )
            .unwrap();
        lines.push((second, ok, why));
        if ok {
            break;
        }
    }
    // three probes refused 10 s apart, everything between deferred without a call, the fourth
    // probe took at 130 s; no failure, no hold, no wake
    assert_eq!(*tools.1.borrow(), 4, "{lines:?}");
    assert!(lines.last().is_some_and(|l| l.0 == 130 && l.1), "{lines:?}");
    assert!(lines
        .iter()
        .filter(|l| !l.1)
        .all(|l| l.2.starts_with("deferred: ")));
    assert!(state.failures.is_empty() && state.failed_run.is_empty());
    assert!(state.unchanged_fail.is_empty() && state.refusal_hold.is_empty());
    assert!(state.gave_up.is_empty());
    assert!(state.cover.is_none());
    // another application's window over the point is no transient: a failure as before
    struct Other;
    impl Tools for Other {
        fn call(&self, _: &str, _: &Value) -> Result<Value> {
            Err(Error::new(
                "input_point_occluded",
                "Window 3670 owned by PID 31316 at level 3 covers the pointer target",
            ))
        }
    }
    let mut state = State {
        clock: START,
        wall: Some(0),
        ..State::default()
    };
    let (ok, why) = state
        .act(
            &Other,
            "l",
            "hoi4_army_create",
            json!({"state_id": 559}),
            "t",
        )
        .unwrap();
    assert!(!ok && why.starts_with("input_point_occluded"));
    assert_eq!(state.failed_run.len(), 1);
    assert!(state.cover.is_none());
}

/// AN EVENT'S ANSWER NEVER USES UP THE DAY'S FULL RUN (a full run woken by a
/// new event returned after the answer, before its lanes' turns, yet counted as the day's full
/// run, so each answer moved the war's rounds, picks, dated and due rows a game day later): the
/// answer's turn is an `event` row, the day's full run stays due from the last full run that
/// reached its lanes.
#[test]
fn an_event_answer_never_uses_up_the_days_full_run() {
    let tools = Stack::new(json!([germany_55()]), vec![]);
    let plan = film_plan();
    let mut state = State::default();
    state.sched.slice.last_full = Some(START - 3);
    state.sched.slice.plan = Some(plan.clone());
    cadence_turn(&mut state, &tools, &plan, "l", START).unwrap();
    let row = std::mem::take(&mut state.sched.slice.row);
    assert_eq!(row["kind"], json!("event"), "{row}");
    assert_eq!(
        row["cause"],
        json!("an event the last full run did not see is open")
    );
    assert_eq!(row["lanes_ran"], json!(false));
    assert!(tools.open_ids().is_empty(), "the event was answered");
    assert_eq!(
        state.sched.slice.last_full,
        Some(START - 3),
        "the day's full run stays due as it was"
    );
    // the next turn of the day is a slice; the day's full run comes a game day after the last
    // full run that reached its lanes, not a game day after the answer
    cadence_turn(&mut state, &tools, &plan, "l", START + 1).unwrap();
    assert_eq!(
        std::mem::take(&mut state.sched.slice.row)["kind"],
        json!("slice")
    );
    cadence_turn(&mut state, &tools, &plan, "l", START - 3 + DAY).unwrap();
    let row = std::mem::take(&mut state.sched.slice.row);
    assert_eq!(row["kind"], json!("full"), "{row}");
    assert_eq!(row["lanes_ran"], json!(true));
    assert!(state
        .sched
        .slice
        .last_full
        .is_some_and(|h| h >= START - 3 + DAY));
}
