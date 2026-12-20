use super::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

/// Live state a test moves: what is researched, who is at war, what is busy.
#[derive(Default)]
struct World {
    researched: RefCell<BTreeSet<String>>,
    at_war: RefCell<BTreeSet<String>>,
    busy: RefCell<BTreeSet<String>>,
    unreadable: bool,
}

impl Facts for World {
    fn holds(&self, need: &Need) -> Option<bool> {
        if self.unreadable {
            return None;
        }
        Some(match need {
            Need::Tech(t) => self.researched.borrow().contains(t),
            Need::AtWar(c) => self.at_war.borrow().contains(c),
            Need::Free(o) => !self.busy.borrow().contains(o),
            Need::Clear(_) | Need::Changed { .. } => false,
        })
    }
}

/// A lane's hour: release what reads true, then send each wanted order that is not held; the
/// game refuses while `refuses` says so. Returns the orders sent.
fn hour(
    ledger: &mut Refusals,
    world: &World,
    h: GameHour,
    wants: &[&str],
    refuses: &dyn Fn(&str) -> Option<(String, Cause)>,
) -> Vec<String> {
    ledger.release("lane", world, h);
    let mut sent = Vec::new();
    for key in wants {
        if ledger.is_held(key) {
            continue;
        }
        assert!(ledger.may_send(key));
        sent.push(key.to_string());
        if let Some((code, cause)) = refuses(key) {
            ledger.refuse("lane", key, &code, classify(&code, cause), h);
        }
    }
    sent
}

// a building whose technology is not researched is refused; the queue moves every hour; it is
// sent once, held on the technology (published as a need), and sent again the hour it is researched
#[test]
fn a_building_refused_for_its_technology_waits_for_the_technology_not_the_queue() {
    let world = World::default();
    let mut ledger = Refusals::default();
    let (building, tech) = ("building_b", "tech_t");
    let key = format!("{building}:state_1");
    let refuses = |_: &str| {
        (!world.researched.borrow().contains(tech)).then(|| {
            (
                "refused_by_game_check".to_string(),
                Cause::Missing(Need::Tech(tech.into())),
            )
        })
    };
    let mut sends = 0;
    for h in 0..24 * 30 {
        sends += hour(&mut ledger, &world, h, &[&key], &refuses).len();
    }
    assert_eq!(
        sends, 1,
        "refused once, never resent while the technology is missing"
    );
    assert_eq!(ledger.tech_needs(), vec![(tech.to_string(), key.clone())]);
    world.researched.borrow_mut().insert(tech.into());
    let sent = hour(&mut ledger, &world, 24 * 30, &[&key], &refuses);
    assert_eq!(
        sent,
        vec![key.clone()],
        "released the hour the technology reads researched"
    );
    assert!(!ledger.is_held(&key));
    assert_eq!(ledger.resent_unchanged, 0);
}

// an attaché to a country not at war: held until that country is at war
#[test]
fn an_order_needing_a_war_is_held_until_the_target_is_at_war() {
    let world = World::default();
    let mut ledger = Refusals::default();
    let target = "country_x";
    let key = format!("attache:{target}");
    let refuses = |_: &str| {
        (!world.at_war.borrow().contains(target)).then(|| {
            (
                "not_applied".to_string(),
                Cause::Missing(Need::AtWar(target.into())),
            )
        })
    };
    let mut sends = 0;
    for h in 0..24 * 110 {
        sends += hour(&mut ledger, &world, h, &[&key], &refuses).len();
    }
    assert_eq!(sends, 1);
    world.at_war.borrow_mut().insert(target.into());
    assert_eq!(
        hour(&mut ledger, &world, 24 * 110, &[&key], &refuses).len(),
        1
    );
    assert_eq!(ledger.resent_unchanged, 0);
}

// a technology the game cannot start (no tree folder, already owned): held for the run, the slot
// takes the next one at once
#[test]
fn an_unstartable_research_is_held_for_the_run_and_the_slot_takes_the_next() {
    let world = World::default();
    let mut ledger = Refusals::default();
    let (bad, good) = ("research:tech_hidden", "research:tech_open");
    let refuses = |k: &str| {
        (k == bad).then(|| {
            (
                "already_researched".to_string(),
                Cause::Missing(Need::Changed {
                    what: "researched".into(),
                    sig: 1,
                }),
            )
        })
    };
    // the decider: the first wanted order not held
    let mut picked = Vec::new();
    for h in 0..24 * 60 {
        ledger.release("lane", &world, h);
        let pick = [bad, good]
            .into_iter()
            .find(|k| !ledger.is_held(k))
            .unwrap();
        if h == 0 || pick != *picked.last().unwrap() {
            picked.push(pick);
        }
        if let Some((code, cause)) = refuses(pick) {
            assert!(ledger.may_send(pick));
            ledger.refuse("lane", pick, &code, classify(&code, cause), h);
        }
    }
    assert_eq!(
        picked,
        vec![bad, good],
        "refused once, then the next technology the same hour on"
    );
    assert_eq!(ledger.held(bad).unwrap().cause.class(), "impossible");
    world.researched.borrow_mut().insert("anything".into());
    ledger.release("lane", &world, 24 * 61);
    assert!(
        ledger.is_held(bad),
        "an impossibility is not released by a change of the researched set"
    );
}

// an operative on a mission is refused; another operative is chosen; the busy one is released when
// it reads free
#[test]
fn a_busy_object_is_held_until_it_reads_free_and_the_decider_takes_another() {
    let world = World::default();
    let mut ledger = Refusals::default();
    world.busy.borrow_mut().insert("operative_a".into());
    let refuses = |k: &str| {
        let op = k.trim_start_matches("assign:");
        world.busy.borrow().contains(op).then(|| {
            (
                "operative_busy".to_string(),
                Cause::Missing(Need::Free(op.into())),
            )
        })
    };
    let first = hour(&mut ledger, &world, 0, &["assign:operative_a"], &refuses);
    assert_eq!(first.len(), 1);
    assert_eq!(
        ledger.held("assign:operative_a").unwrap().cause,
        Cause::Missing(Need::Free("operative_a".into()))
    );
    // the same hour the decider, told the cause, takes the other operative
    let other = hour(
        &mut ledger,
        &world,
        0,
        &["assign:operative_a", "assign:operative_b"],
        &refuses,
    );
    assert_eq!(other, vec!["assign:operative_b".to_string()]);
    for h in 1..24 * 10 {
        assert!(hour(&mut ledger, &world, h, &["assign:operative_a"], &refuses).is_empty());
    }
    world.busy.borrow_mut().clear();
    assert_eq!(
        hour(&mut ledger, &world, 240, &["assign:operative_a"], &refuses).len(),
        1
    );
}

#[test]
fn an_unreadable_condition_keeps_the_hold_and_is_named_once_a_day() {
    let world = World {
        unreadable: true,
        ..Default::default()
    };
    let mut ledger = Refusals::default();
    ledger.refuse(
        "lane",
        "k",
        "refused_by_game_check",
        Cause::Missing(Need::Tech("t".into())),
        0,
    );
    let rows: usize = (0..48)
        .map(|h| ledger.release("lane", &world, h).len())
        .sum();
    assert_eq!(rows, 2, "one UNKNOWN row a day");
    assert!(ledger.is_held("k"));
    assert!(!ledger.may_send("k"));
    assert_eq!(
        ledger.resent_unchanged, 1,
        "a send of a held order is counted as the defect it is"
    );
}

#[test]
fn the_daily_row_counts_refusals_by_cause_and_releases() {
    let world = World::default();
    let mut ledger = Refusals::default();
    assert!(ledger.daily("lane", 0).is_none());
    ledger.refuse("lane", "a", "x", Cause::Missing(Need::Tech("t".into())), 1);
    ledger.refuse(
        "lane",
        "b",
        "invalid_arguments",
        classify("invalid_arguments", Cause::Missing(Need::Tech("t".into()))),
        1,
    );
    world.researched.borrow_mut().insert("t".into());
    ledger.release("lane", &world, 2);
    let row = ledger.daily("lane", 24).unwrap();
    assert_eq!(row["inputs"]["refused_by_cause"]["missing_prerequisite"], 1);
    assert_eq!(row["inputs"]["refused_by_cause"]["wrong_form"], 1);
    assert_eq!(row["inputs"]["released"], 1);
    assert_eq!(row["inputs"]["held_by_cause"]["wrong_form"], 1);
    assert!(ledger.daily("lane", 30).is_none(), "one row a day");
}
