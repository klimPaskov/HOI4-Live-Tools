use super::*;
use std::sync::{mpsc, Arc};

fn far() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[test]
fn an_order_waits_for_the_holder_instead_of_being_refused() {
    let gate = Arc::new(Gate::new());
    let state = Arc::new(Mutex::new(0));
    let held = gate
        .hold(&state, "holder", Priority::Economy, far())
        .unwrap();
    let (g, s) = (gate.clone(), state.clone());
    let waiter = std::thread::spawn(move || {
        assert_eq!(
            take_waited(),
            None,
            "a thread that never asked waited nothing (a read)"
        );
        let started = Instant::now();
        let mut c = g.hold(&s, "waiter", Priority::Urgent, far()).unwrap();
        *c += 1;
        (started.elapsed(), take_waited(), take_waited())
    });
    std::thread::sleep(Duration::from_millis(60));
    drop(held);
    let (waited, noted, again) = waiter.join().unwrap();
    assert!(waited >= Duration::from_millis(50), "{waited:?}");
    // the wait the call's [action] row reports, taken once
    assert!(
        noted.is_some_and(|n| n >= Duration::from_millis(50) && n <= waited),
        "{noted:?}"
    );
    assert_eq!(again, None);
    assert_eq!(*state.lock().unwrap(), 1);
}

#[test]
fn past_its_deadline_an_order_is_refused_naming_the_holder() {
    let gate = Gate::new();
    let state = Mutex::new(0);
    let _held = gate
        .hold(&state, "hoi4_officer_corps", Priority::Economy, far())
        .unwrap();
    let e = gate
        .hold(
            &state,
            "hoi4_army_front",
            Priority::Urgent,
            Instant::now() + Duration::from_millis(30),
        )
        .err()
        .unwrap();
    assert_eq!(e.code, "input_busy");
    assert!(
        e.message.contains("held by hoi4_officer_corps for"),
        "{}",
        e.message
    );
    assert!(e.message.contains("waited"), "{}", e.message);
}

#[test]
fn waiting_orders_are_served_by_priority_then_arrival() {
    let gate = Arc::new(Gate::new());
    let state = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let held = gate
        .hold(&state, "holder", Priority::Economy, far())
        .unwrap();
    let mut joins = Vec::new();
    for (tool, p) in [
        ("camera", Priority::Cosmetic),
        ("production", Priority::Economy),
        ("front", Priority::Urgent),
        ("event", Priority::Urgent),
    ] {
        let (g, s) = (gate.clone(), state.clone());
        let queued = gate.waiting();
        joins.push(std::thread::spawn(move || {
            let mut c = g.hold(&s, tool, p, far()).unwrap();
            c.push(tool);
        }));
        // arrival order is the order of this list: each order is in the queue before the next is sent
        while gate.waiting() == queued {
            std::thread::yield_now();
        }
    }
    drop(held);
    for j in joins {
        j.join().unwrap();
    }
    assert_eq!(
        *state.lock().unwrap(),
        vec!["front", "event", "production", "camera"]
    );
}

/// Under load (many waiters of one priority, the holder letting go while they wake), the queue serves them in
/// the order they entered it: the arrival is stamped under the queue's lock when an order enters, so only the
/// order of entering decides, never which waiter's thread wakes first.
#[test]
fn waiters_of_one_priority_are_served_in_arrival_order_under_load() {
    let gate = Arc::new(Gate::new());
    let state = Arc::new(Mutex::new(Vec::<usize>::new()));
    let held = gate
        .hold(&state, "holder", Priority::Economy, far())
        .unwrap();
    let mut joins = Vec::new();
    for n in 0..32 {
        let (g, s) = (gate.clone(), state.clone());
        let queued = gate.waiting();
        joins.push(std::thread::spawn(move || {
            let mut c = g.hold(&s, "army_front", Priority::Urgent, far()).unwrap();
            c.push(n);
        }));
        while gate.waiting() == queued {
            std::thread::yield_now();
        }
    }
    drop(held);
    for j in joins {
        j.join().unwrap();
    }
    assert_eq!(*state.lock().unwrap(), (0..32).collect::<Vec<_>>());
}

#[test]
fn a_lock_taken_outside_the_queue_is_waited_for_too() {
    let gate = Gate::new();
    let state = Arc::new(Mutex::new(0));
    let s = state.clone();
    let (tx, rx) = mpsc::channel();
    let outside = std::thread::spawn(move || {
        let _g = s.lock().unwrap();
        tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(40));
    });
    rx.recv().unwrap();
    let c = gate.hold(&state, "order", Priority::Economy, far());
    assert!(c.is_ok());
    drop(c);
    outside.join().unwrap();
}

#[test]
fn the_caller_sets_priority_and_deadline_and_a_call_without_gets_the_kind_default() {
    let _c = calling("hoi4_camera");
    assert_eq!(current().1, Priority::Cosmetic);
    let (tool, p, deadline) = with_order(
        Priority::Urgent,
        Some(Instant::now() + Duration::from_millis(10)),
        || {
            let _c = calling("hoi4_camera");
            current()
        },
    );
    assert_eq!((tool.as_str(), p), ("hoi4_camera", Priority::Urgent));
    assert!(deadline <= Instant::now() + Duration::from_millis(10));
    assert_eq!(Priority::of_tool("hoi4_army_front"), Priority::Urgent);
    assert_eq!(Priority::of_tool("hoi4_event_choose"), Priority::Urgent);
    assert_eq!(Priority::of_tool("hoi4_production_set"), Priority::Economy);
}

#[test]
fn an_order_that_would_miss_its_deadline_behind_one_more_hold_goes_before_unit_orders() {
    // a late-war bed: the diplomacy lane ran once in 121 game hours, its acts waiting behind a
    // stream of unit orders until their deadline answered input_busy
    let now = Instant::now();
    let hold = Some(Duration::from_millis(300));
    let unit = (Priority::Urgent, 1, now + Duration::from_secs(8));
    let declaration_fresh = (Priority::Economy, 2, now + Duration::from_secs(4));
    let declaration_due = (Priority::Economy, 3, now + Duration::from_millis(200));
    // with time to spare, priority then arrival: the unit order first
    assert_eq!(
        first_waiting(&[unit, declaration_fresh], now, hold),
        Some(unit)
    );
    // one more hold would pass its deadline: it goes first
    assert_eq!(
        first_waiting(&[unit, declaration_fresh, declaration_due], now, hold),
        Some(declaration_due)
    );
    // two due: the earlier deadline first
    let unit_due = (Priority::Urgent, 4, now + Duration::from_millis(100));
    assert_eq!(
        first_waiting(&[declaration_due, unit_due, unit], now, hold),
        Some(unit_due)
    );
    // no hold measured yet: priority then arrival, as before
    assert_eq!(
        first_waiting(&[declaration_due, unit], now, None),
        Some(unit)
    );
}
