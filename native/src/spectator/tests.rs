use super::*;
use serde_json::json;

/// t5a (5 Dec 2026, West 1940, the May war take): battles and plan orders of the run's 16 state
/// snapshots, with the 1.20.1 map positions of what they name (e287/mkfixture287.py).
fn fixture() -> Value {
    serde_json::from_str(include_str!("t5a.json")).unwrap()
}

fn lookups(
    f: &Value,
) -> (
    impl Fn(i32) -> Option<Point> + '_,
    impl Fn(i32) -> Option<Point> + '_,
) {
    let p = |key: &str, id: i32| -> Option<Point> {
        let v = &f[key][id.to_string()];
        Some((v[0].as_f64()?, v[1].as_f64()?))
    };
    (move |id| p("provinces", id), move |id| p("states", id))
}

fn state_point(f: &Value, id: i32) -> Point {
    let v = &f["states"][id.to_string()];
    (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
}

#[test]
fn t5a_may_1940_war_subject_is_the_belgian_front_never_north_africa() {
    let f = fixture();
    let (prov, state) = lookups(&f);
    // Belgium (6) and Gelderland (35): the Low Countries front of the May war
    let low = [state_point(&f, 6), state_point(&f, 35)];
    let africa: Vec<Point> = f["north_africa"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| state_point(&f, s.as_i64().unwrap() as i32))
        .collect();
    let mut checked = 0;
    for snap in f["snapshots"].as_array().unwrap() {
        let date = snap["date"].as_str().unwrap();
        if date < "1940.05.11" {
            continue;
        }
        let spots = war_spots(&snap["battles"], &snap["armies"], &prov, &state);
        let s = subject(&spots).unwrap_or_else(|| panic!("{date}: no war subject"));
        let to_low = low
            .iter()
            .map(|p| dist(*p, s.centre))
            .fold(f64::MAX, f64::min);
        let to_africa = africa
            .iter()
            .map(|p| dist(*p, s.centre))
            .fold(f64::MAX, f64::min);
        assert!(
            to_low < FRAME_RADIUS,
            "{date}: subject {s:?} is {to_low:.0} from the Low Countries"
        );
        assert!(
            to_africa > 2.0 * FRAME_RADIUS,
            "{date}: subject {s:?} near North Africa"
        );
        assert!((UNIT_LOW..=UNIT_HIGH).contains(&s.height), "{date}: {s:?}");
        checked += 1;
    }
    assert!(checked >= 8, "only {checked} war snapshots");
}

#[test]
fn t5a_the_held_subject_moves_rarely_and_never_back_and_forth() {
    let f = fixture();
    let (prov, state) = lookups(&f);
    let mut held: Option<(Subject, f64)> = None;
    let mut takes: Vec<Point> = Vec::new();
    // one camera step every 20 s of the take; the snapshots are about that far apart
    let mut clock = 0.0;
    for snap in f["snapshots"].as_array().unwrap() {
        for _ in 0..2 {
            clock += 20.0;
            let spots = war_spots(&snap["battles"], &snap["armies"], &prov, &state);
            let now_w = held
                .as_ref()
                .map_or(0.0, |(h, _)| weight_at(&spots, h.centre));
            let pick = subject(&spots);
            let choice = decide(held.as_ref().map(|(h, at)| (h, clock - at)), now_w, pick);
            if let Choice::Take(s) = choice {
                takes.push(s.centre);
                held = Some((s, clock));
            }
        }
    }
    // 32 steps over the take: a handful of subject moves, not one per step
    assert!(takes.len() <= 8, "{} moves: {takes:?}", takes.len());
    // no ping-pong: never back to the place held two moves before
    for w in takes.windows(3) {
        assert!(
            dist(w[0], w[2]) > SAME_PLACE || dist(w[0], w[1]) <= SAME_PLACE,
            "back and forth: {w:?}"
        );
    }
}

fn subj(x: f64, w: f64) -> Subject {
    Subject {
        centre: (x, 0.0),
        state: Some(1),
        height: 400.0,
        weight: w,
        kind: "battle",
    }
}

#[test]
fn the_hold_keeps_a_subject_for_its_minimum_and_takes_only_a_clearly_busier_place() {
    let old = subj(0.0, 10.0);
    // nothing held: take
    assert_eq!(
        decide(None, 0.0, Some(subj(500.0, 1.0))),
        Choice::Take(subj(500.0, 1.0))
    );
    // no candidate: keep
    assert_eq!(decide(Some((&old, 100.0)), 10.0, None), Choice::Keep);
    // elsewhere and much busier, but held too short: keep
    assert_eq!(
        decide(Some((&old, 10.0)), 10.0, Some(subj(900.0, 50.0))),
        Choice::Keep
    );
    // held long enough, elsewhere, busier by the margin: take
    assert_eq!(
        decide(Some((&old, 60.0)), 10.0, Some(subj(900.0, 15.0))),
        Choice::Take(subj(900.0, 15.0))
    );
    // held long enough, elsewhere, only a little busier: keep
    assert_eq!(
        decide(Some((&old, 60.0)), 10.0, Some(subj(900.0, 12.0))),
        Choice::Keep
    );
    // nothing happens at the held place any more: take
    assert_eq!(
        decide(Some((&old, 60.0)), 0.0, Some(subj(900.0, 1.0))),
        Choice::Take(subj(900.0, 1.0))
    );
    // the same place: keep (no move for a small drift)
    assert_eq!(
        decide(Some((&old, 60.0)), 10.0, Some(subj(15.0, 30.0))),
        Choice::Keep
    );
}

#[test]
fn live_armies_read_with_plan_rows_gives_the_push_and_the_front() {
    let at = |s: i32| Some((s as f64 * 100.0, 0.0));
    let armies = json!({"armies": [{"army": "A", "plan": [
        {"kind": "front", "executing": true, "divisions": 10, "line": {"states": [1, 2]},
         "offensives": [{"executing": true, "divisions": 10, "target": {"states": [3]}, "path_states": [2]}]},
        {"kind": "front", "executing": true, "divisions": 5, "line": {"states": [20]}},
        {"kind": "front", "executing": false, "divisions": 5, "line": {"states": [40]}}]}],
        "army_groups": []});
    let spots = war_spots(&json!({}), &armies, &|_| None, &at);
    let whys: Vec<(&str, Option<i32>)> = spots.iter().map(|s| (s.why, s.state)).collect();
    assert_eq!(
        whys,
        vec![("push", Some(2)), ("push", Some(3)), ("front", Some(20))]
    );
    // the push (3 per state) outweighs the idle front (0.5): the subject is the push
    let s = subject(&spots).unwrap();
    assert!(s.centre.0 > 150.0 && s.centre.0 < 350.0, "{s:?}");
    assert_eq!(s.kind, "push");
}

#[test]
fn a_battle_far_from_the_push_wins_by_its_divisions() {
    let prov = |p: i32| Some((p as f64, 0.0));
    let at = |s: i32| Some((s as f64, 0.0));
    let battles = json!({"list": [
        {"province": 3000, "state": 3000, "our_engaged": 6, "their_engaged": 6, "our_reserve": 4, "their_reserve": 0}]});
    let armies = json!({"armies": [{"plan": [{"kind": "front", "executing": true, "divisions": 4,
        "offensives": [{"executing": true, "divisions": 4, "target": {"states": [100]}}]}]}]});
    let s = subject(&war_spots(&battles, &armies, &prov, &at)).unwrap();
    assert_eq!(s.centre, (3000.0, 0.0));
    assert_eq!(s.kind, "battle");
    assert_eq!(s.state, Some(3000));
}

#[test]
fn peace_rests_on_the_drawn_front_then_on_the_capital_never_on_where_orders_act() {
    // t5a April 1940: the plans along the western border are drawn but not executing
    let f = fixture();
    let (_, state) = lookups(&f);
    let april = &f["snapshots"][0]["armies"];
    let drawn = drawn_spots(april, &state);
    let s = peace_subject(&drawn, None).expect("a drawn front");
    assert_eq!(s.kind, "border");
    assert!(!war_kind(s.kind));
    // the West: within two frames of Belgium/Gelderland, never North Africa
    let low = [state_point(&f, 6), state_point(&f, 35)];
    let to_low = low
        .iter()
        .map(|p| dist(*p, s.centre))
        .fold(f64::MAX, f64::min);
    assert!(to_low < 2.0 * FRAME_RADIUS, "{s:?}");
    // nothing drawn: the capital at unit zoom
    let home = peace_subject(&[], Some(((3075.0, 1610.0), 64))).unwrap();
    assert_eq!(
        (home.kind, home.state, home.height),
        ("home", Some(64), UNIT)
    );
    assert_eq!(peace_subject(&[], None), None);
    // a war subject replaces the home or the border at once
    let war = Subject {
        kind: "battle",
        ..s.clone()
    };
    let far_war = Subject {
        centre: (s.centre.0 + 500.0, s.centre.1),
        ..war
    };
    assert_eq!(
        decide(Some((&home, 1.0)), 0.0, Some(far_war.clone())),
        Choice::Take(far_war)
    );
}

#[test]
fn c287a_at_war_the_fighting_replaces_an_acting_state_at_once() {
    // c287a (5 Dec 2026): 'acting' Nassau (55) was held from before the war into the May battles
    let f = fixture();
    let (prov, state) = lookups(&f);
    let acting = Subject {
        centre: state_point(&f, 55),
        state: Some(55),
        height: UNIT,
        weight: 1.0,
        kind: "acting",
    };
    let mut wars = 0;
    for snap in f["snapshots"].as_array().unwrap() {
        let spots = war_spots(&snap["battles"], &snap["armies"], &prov, &state);
        let Some(s) = subject(&spots) else { continue };
        wars += 1;
        let busy = weight_at(&spots, acting.centre);
        // held only 5 s, and its place lies near the front: the war subject still wins
        assert_eq!(
            decide(Some((&acting, 5.0)), busy, Some(s.clone())),
            Choice::Take(s),
            "{}",
            snap["date"]
        );
    }
    assert!(wars >= 8);
}

#[test]
fn unit_zoom_is_the_goto_height_and_not_the_strategic_views_c287a_accepted() {
    // 327: the director goto's unit-level Belgian front; 511-653 and the Find views 1015/1201
    // showed Europe-wide views on screen
    assert!(unit_zoom(327.0) && unit_zoom(UNIT) && unit_zoom(UNIT_HIGH));
    for far in [511.0, 554.0, 641.0, 653.0, 1015.0, 1201.0] {
        assert!(!unit_zoom(far), "{far}");
    }
}
