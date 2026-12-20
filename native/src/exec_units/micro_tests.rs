//! Synthetic fronts for the micro owner: one own row of provinces (state 1) against an enemy
//! row (state 2) and its rear (state 3); nothing of the real game.
use super::*;
use crate::exec_units::world::{Army, Battle, BattleSide, Div, PlanOrder, Prov, StateInfo};
use std::collections::HashMap;

const DAY0: GameHour = 24 * 100;

struct Map {
    w: World,
}

impl Map {
    /// provinces (id, state), edges of 10 map pixels
    fn new(provs: &[(ProvId, u32)], edges: &[(ProvId, ProvId)]) -> Map {
        let mut w = World {
            player: Some("OWN".into()),
            ..Default::default()
        };
        w.enemies.insert("FOE".into());
        w.hostile.insert("FOE".into());
        for (s, c) in [(1u32, "OWN"), (2, "FOE"), (3, "FOE")] {
            w.states.insert(
                s,
                StateInfo {
                    id: s,
                    controller: Some(c.into()),
                    owner: Some(c.into()),
                    ..Default::default()
                },
            );
        }
        for (p, s) in provs {
            w.provs.insert(
                *p,
                Prov {
                    id: *p,
                    state: *s,
                    terrain: "plains".into(),
                    ..Default::default()
                },
            );
            w.state_provs.entry(*s).or_default().push(*p);
        }
        for (a, b) in edges {
            w.provs.get_mut(a).unwrap().neighbours.push((*b, 10.0));
            w.provs.get_mut(b).unwrap().neighbours.push((*a, 10.0));
        }
        w.armies.push(Army {
            name: "A".into(),
            limit: 24,
            orders: vec![PlanOrder {
                id: 1,
                kind: "front".into(),
                states: vec![1],
                ..Default::default()
            }],
            ..Default::default()
        });
        w.army_index.insert("A".into(), 0);
        w.enemy_at = Some(HashMap::new());
        Map { w }
    }
    fn div(&mut self, id: &str, at: ProvId, fast: bool, plan_order: i64) -> usize {
        let state = self.w.state_of_prov(at);
        let i = self.w.divs.len();
        self.w.divs.push(Div {
            id: id.into(),
            army: Some("A".into()),
            province: Some(at),
            state,
            org: 1.0,
            strength: 1.0,
            supply: 1.0,
            read: true,
            fast,
            plan_order: Some(plan_order),
            ..Default::default()
        });
        self.w.div_index.insert(id.into(), i);
        self.w.armies[0].divs.push(i);
        i
    }
    fn enemy(&mut self, p: ProvId, n: f64) {
        self.w.enemy_at.as_mut().unwrap().insert(p, n);
    }
}

/// own 1,2,3 (front) and 4 (behind 2); enemy 11,12,13 facing them, their rear 20 unread
fn front() -> Map {
    Map::new(
        &[
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 1),
            (11, 2),
            (12, 2),
            (13, 2),
            (20, 3),
        ],
        &[
            (1, 2),
            (2, 3),
            (2, 4),
            (1, 4),
            (1, 11),
            (2, 12),
            (3, 13),
            (11, 12),
            (12, 13),
            (11, 20),
            (12, 20),
            (13, 20),
        ],
    )
}

/// the same front without the enemy's rear: what stands in 11, 12, 13 has no way out
fn ringed() -> Map {
    Map::new(
        &[(1, 1), (2, 1), (3, 1), (4, 1), (11, 2), (12, 2), (13, 2)],
        &[
            (1, 2),
            (2, 3),
            (2, 4),
            (1, 4),
            (1, 11),
            (2, 12),
            (3, 13),
            (11, 12),
            (12, 13),
        ],
    )
}

fn intent_of<'a>(d: &'a Decision, id: &str) -> Option<&'a (Intent, String)> {
    d.intents.get(id)
}

#[test]
fn plug_an_empty_province_beside_an_enemy_stack_is_filled_from_the_nearest_reserve_and_returns_after(
) {
    let mut m = front();
    m.div("line1", 1, false, 1);
    m.div("line3", 3, false, 1);
    m.div("res", 4, false, 0);
    m.enemy(11, 2.0);
    m.enemy(12, 3.0);
    m.enemy(13, 2.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    let (it, cause) = intent_of(&d, "res").expect("the reserve plugs the hole");
    assert_eq!(*it, Intent::Man { at: 2 });
    assert!(cause.starts_with("micro:plug:"), "{cause}");
    // the front divisions on their plan order are never taken
    assert!(intent_of(&d, "line1").is_none() && intent_of(&d, "line3").is_none());
    let row = d.rows.iter().find(|r| r["kind"] == "micro_order").unwrap();
    assert_eq!(row["inputs"]["enemy_beside"], json!(3.0));
    // the next day it stands there: the effect is read, it goes back to its army's plan, the day row counts it
    m.w.divs[2].province = Some(2);
    let d2 = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0 + DAY);
    assert_eq!(
        intent_of(&d2, "res").map(|x| &x.0),
        Some(&Intent::Rejoin { order: 1 })
    );
    assert!(d2
        .rows
        .iter()
        .any(|r| r["kind"] == "micro_effect" && r["result"] == "arrived" && r["order"] == "plug"));
    let day = d2
        .rows
        .iter()
        .find(|r| r["kind"] == "micro_day")
        .expect("day row");
    assert_eq!(day["orders"]["plug"], json!(1));
}

/// A war bed: orders the control layer held were read back a day later as "no effect". A held
/// order is closed the same hour with its reason, spent, and the next day's plug goes around it.
#[test]
fn an_order_control_holds_is_closed_the_same_hour_with_its_reason_and_the_next_decision_goes_around_it(
) {
    let mut m = front();
    m.div("line1", 1, false, 1);
    m.div("line3", 3, false, 1);
    m.div("res", 4, false, 0);
    m.enemy(11, 2.0);
    m.enemy(12, 3.0);
    m.enemy(13, 2.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    assert!(intent_of(&d, "res").is_some());
    let row = held(&mut mem, "res", "damped", DAY0).expect("a held row");
    assert_eq!(row["result"], "held");
    assert_eq!(row["reason"], "damped");
    assert!(mem.active.is_empty() && mem.spent.contains(&("res".to_string(), Kind::Plug, 2)));
    // an order of an earlier hour is the review's to judge
    assert!(held(&mut mem, "res", "damped", DAY0 + 1).is_none());
    let d2 = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0 + DAY);
    assert!(intent_of(&d2, "res").is_none(), "resent unchanged");
    let day = d2
        .rows
        .iter()
        .find(|r| r["kind"] == "micro_day")
        .expect("day row");
    assert_eq!(day["effects"]["plug:held"], json!(1));
}

/// A war bed: 149 holes declined for no reserve. A line division standing out of contact (its
/// army's depth) plugs the hole when no reserve is there; a front-line one never does.
#[test]
fn plug_takes_the_armys_depth_when_no_reserve_stands_and_never_a_foot_of_the_front() {
    let mut m = front();
    m.div("line1", 1, false, 1);
    m.div("line3", 3, false, 1);
    m.div("depth", 4, false, 1);
    m.enemy(11, 2.0);
    m.enemy(12, 3.0);
    m.enemy(13, 2.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    assert_eq!(
        intent_of(&d, "depth").map(|x| &x.0),
        Some(&Intent::Man { at: 2 })
    );
    assert!(intent_of(&d, "line1").is_none() && intent_of(&d, "line3").is_none());
}

#[test]
fn never_delays_a_plan_order_a_division_another_source_took_or_one_marching_is_never_ordered() {
    let mut m = front();
    m.div("line1", 1, false, 1);
    m.div("line3", 3, false, 1);
    m.div("res", 4, false, 0);
    let walk = m.div("walker", 4, false, 0);
    m.w.divs[walk].heading = Some(1);
    m.enemy(12, 3.0);
    let mut taken = OpIntents::new();
    taken.insert(
        "res".into(),
        (Intent::Close { to: 12 }, "op:close:12".into()),
    );
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &taken, &cp, &mut mem, DAY0);
    assert!(d.intents.is_empty(), "{:?}", d.intents);
    assert!(d
        .rows
        .iter()
        .any(|x| x["kind"] == "micro_declined" && x["why"] == "no_reserve_in_time"));
    // a border hold is never taken either
    let mut a2 = Allocation::default();
    a2.task.insert("res".into(), Task::Hold("b".into()));
    let mut mem2 = Memory::default();
    let d2 = decide(&m.w, &a2, &OpIntents::new(), &cp, &mut mem2, DAY0);
    assert!(intent_of(&d2, "res").is_none());
    // its orders go under every plan order's value
    const { assert!(MICRO_VALUE < 1.0) };
}

#[test]
fn rescue_a_division_about_to_be_cut_off_steps_back_through_its_neck() {
    let mut m = front();
    m.div("line1", 1, false, 1);
    m.div("line3", 3, false, 1);
    // ahead in enemy land at 12: one own neighbour (2) left, enemy stacks at 11 and 13
    m.div("ahead", 12, false, 1);
    m.enemy(11, 2.0);
    m.enemy(13, 2.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    let (it, cause) = intent_of(&d, "ahead").expect("rescued");
    assert_eq!(*it, Intent::Withdraw { to: 2 });
    assert!(cause.starts_with("micro:rescue:12->2"), "{cause}");
}

#[test]
fn rescue_a_breaking_defender_steps_back_and_a_fresh_division_takes_its_place() {
    let mut m = front();
    let l1 = m.div("line1", 1, false, 1);
    let l3 = m.div("line3", 3, false, 1);
    let b = m.div("broken", 2, false, 1);
    m.div("fresh", 4, false, 0);
    for i in [l1, l3, b] {
        m.w.divs[i].in_combat = true;
    }
    m.w.divs[b].org = 0.1;
    m.enemy(11, 2.0);
    m.enemy(12, 3.0);
    m.enemy(13, 2.0);
    m.w.battles.push(Battle {
        id: 1,
        province: Some(2),
        state: Some(1),
        we_win: Some(false),
        ours: BattleSide {
            divisions: vec![("broken".into(), 0.1)],
            ..Default::default()
        },
        ..Default::default()
    });
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    // back to the safest own neighbour (4: no enemy beside it), the fresh one into 2
    assert_eq!(
        intent_of(&d, "broken").map(|x| &x.0),
        Some(&Intent::Withdraw { to: 4 })
    );
    let (it, cause) = intent_of(&d, "fresh").expect("relief");
    assert_eq!(*it, Intent::Man { at: 2 });
    assert!(cause.starts_with("micro:relieve:"), "{cause}");
}

#[test]
fn reduce_a_closed_pocket_is_attacked_from_all_sides_in_its_weakest_province_and_counted_reduced() {
    let mut m = ringed();
    // 12 is ringed: own 2 below, our divisions standing in 11 and 13 beside it
    m.div("s", 2, false, 1);
    m.div("w", 11, false, 1);
    m.div("e", 13, false, 1);
    m.enemy(12, 2.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    for id in ["s", "w", "e"] {
        let (it, cause) = intent_of(&d, id).unwrap_or_else(|| panic!("{id} attacks: {:?}", d.rows));
        assert_eq!(*it, Intent::Exploit { to: 12 });
        assert!(cause.starts_with("micro:reduce:"), "{cause}");
    }
    assert!(d
        .rows
        .iter()
        .any(|r| r["kind"] == "micro_pocket" && r["event"] == "closed"));
    // too few beside it for the odds: declined with its inputs, no order
    let mut weak = Memory::default();
    let mut m2 = ringed();
    m2.div("s", 2, false, 1);
    m2.div("w", 11, false, 1);
    m2.div("e", 13, false, 1);
    m2.enemy(12, 9.0);
    let d2 = decide(&m2.w, &a, &OpIntents::new(), &cp, &mut weak, DAY0);
    assert!(d2
        .intents
        .values()
        .all(|x| !x.1.starts_with("micro:reduce")));
    assert!(d2
        .rows
        .iter()
        .any(|r| r["kind"] == "micro_declined" && r["why"] == "odds_below_line"));
    // the next day the pocket is gone (our division in 12, no enemy read there): reduced
    m.enemy(12, 0.0);
    m.w.divs[0].province = Some(12);
    let d3 = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0 + DAY);
    assert!(
        d3.rows
            .iter()
            .any(|r| r["kind"] == "micro_pocket" && r["event"] == "reduced"),
        "{:?}",
        d3.rows
    );
    assert_eq!(mem.reduced, 1);
}

/// own 1,2,3 (+4 behind 1); enemy front 11 (empty: the gap), 12, 13 (stacks); enemy rear 21, 22
/// read empty, 23 unread; 22 lies behind both stacks
fn gap_front() -> Map {
    Map::new(
        &[
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 1),
            (11, 2),
            (12, 2),
            (13, 2),
            (21, 3),
            (22, 3),
            (23, 3),
        ],
        &[
            (1, 2),
            (2, 3),
            (1, 4),
            (1, 11),
            (2, 12),
            (3, 13),
            (11, 12),
            (12, 13),
            (11, 21),
            (21, 22),
            (22, 12),
            (22, 13),
            (22, 23),
            (13, 23),
        ],
    )
}

#[test]
fn breakthrough_armour_drives_through_the_gap_to_the_junction_behind_the_stacks_and_infantry_holds_the_shoulder(
) {
    let mut m = gap_front();
    for k in 0..4 {
        m.div(&format!("pz{k}"), 1, true, 1);
    }
    m.div("inf", 4, false, 0);
    m.div("line2", 2, false, 1);
    m.div("line3", 3, false, 1);
    m.enemy(11, 0.0);
    m.enemy(12, 3.0);
    m.enemy(13, 3.0);
    m.enemy(21, 0.0);
    m.enemy(22, 0.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    for k in 0..4 {
        let (it, cause) =
            intent_of(&d, &format!("pz{k}")).unwrap_or_else(|| panic!("pz{k}: {:?}", d.rows));
        assert_eq!(*it, Intent::Exploit { to: 22 }, "{cause}");
        assert!(cause.starts_with("micro:breakthrough:"), "{cause}");
    }
    assert_eq!(
        intent_of(&d, "inf").map(|x| &x.0),
        Some(&Intent::Man { at: 11 })
    );
    let row = d
        .rows
        .iter()
        .find(|r| r["kind"] == "micro_order" && r["order"] == "breakthrough")
        .unwrap();
    assert_eq!(row["inputs"]["enemy_behind"], json!(6.0));
    assert_eq!(row["inputs"]["junction"], json!(22));

    // NO EFFECT, NEVER AGAIN UNCHANGED: a day on, the armour stands where it stood (refused):
    // the order is spent, and the same drive to 22 is not ordered again
    let d2 = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0 + DAY);
    assert!(d2.rows.iter().any(|r| r["kind"] == "micro_effect"
        && r["result"] == "no_effect"
        && r["order"] == "breakthrough"));
    for k in 0..4 {
        assert_ne!(
            intent_of(&d2, &format!("pz{k}")).map(|x| &x.0),
            Some(&Intent::Exploit { to: 22 })
        );
    }
    assert!(d2
        .rows
        .iter()
        .any(|r| r["kind"] == "micro_declined" && r["order"] == "breakthrough"));
}

#[test]
fn breakthrough_without_the_force_for_the_counterattack_is_declined_with_its_inputs() {
    let mut m = gap_front();
    m.div("pz0", 1, true, 1);
    m.enemy(11, 0.0);
    m.enemy(12, 3.0);
    m.enemy(13, 3.0);
    m.enemy(21, 0.0);
    m.enemy(22, 0.0);
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    assert!(intent_of(&d, "pz0").is_none());
    let r = d
        .rows
        .iter()
        .find(|r| r["kind"] == "micro_declined" && r["order"] == "breakthrough")
        .expect("declined");
    assert_eq!(r["why"], "odds_below_line");
    assert!(r["inputs"]["odds"].as_f64().unwrap() < cp.stop_odds);
}

/// A war bed: 215 drives declined, every fast division on a group plan's line. A drive short of
/// force sizes the mobile reserve: the idle fast division of the main effort goes out of the line
/// to the quiet own province that reaches the gap, is held there every hour, and goes back to its
/// army's plan when no gap is expected.
#[test]
fn a_drive_short_of_fast_divisions_sizes_the_mobile_reserve_and_it_returns_when_no_gap_is_expected()
{
    let mut m = gap_front();
    let pz = m.div("pz0", 1, true, 1);
    m.enemy(11, 0.0);
    m.enemy(12, 3.0);
    m.enemy(13, 3.0);
    m.enemy(21, 0.0);
    m.enemy(22, 0.0);
    let a = Allocation::default();
    let mut cp = ControlParams::default();
    cp.mobile.insert("G".into(), "A".into());
    let mut mem = Memory::default();
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    let r = d
        .rows
        .iter()
        .find(|r| r["kind"] == "micro_reserve" && r["event"] == "day")
        .expect("reserve row");
    assert!(r["need"].as_u64().unwrap() >= 1, "{r}");
    assert_eq!(r["spot"], json!(4), "{r}");
    assert_eq!(
        intent_of(&d, "pz0").map(|x| &x.0),
        Some(&Intent::Reserve { at: 4 })
    );
    assert!(mem.reserve.contains("pz0"));
    // it stands there: held out of the line each hour (no order), never returned while gaps stay
    m.w.divs[pz].province = Some(4);
    m.w.divs[pz].plan_order = Some(0);
    let h = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0 + DAY + 1);
    assert_eq!(
        intent_of(&h, "pz0").map(|x| &x.0),
        Some(&Intent::Follow),
        "{:?}",
        h.rows
    );
    // the enemy stacks gone: no gap expected, the reserve goes back to its army's plan
    m.enemy(12, 0.0);
    m.enemy(13, 0.0);
    let d3 = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0 + 2 * DAY);
    assert_eq!(
        intent_of(&d3, "pz0").map(|x| &x.0),
        Some(&Intent::Rejoin { order: 1 }),
        "{:?}",
        d3.rows
    );
    assert!(mem.reserve.is_empty());
}

/// A drive is valued by the enemy divisions its junction cuts from their country's main body.
#[test]
fn a_junction_that_cuts_enemy_divisions_off_is_valued_by_them() {
    let mut m = gap_front();
    m.enemy(11, 0.0);
    m.enemy(12, 1.0);
    m.enemy(13, 2.0);
    m.enemy(21, 0.0);
    m.enemy(22, 0.0);
    m.enemy(23, 0.0);
    // the enemy's main body runs on past its rear: 23 - 24 - 25 - 21
    for p in [24, 25] {
        m.w.provs.insert(
            p,
            Prov {
                id: p,
                state: 3,
                terrain: "plains".into(),
                ..Default::default()
            },
        );
        m.w.state_provs.entry(3).or_default().push(p);
    }
    for (x, y) in [(23, 24), (24, 25), (25, 21)] {
        m.w.provs.get_mut(&x).unwrap().neighbours.push((y, 10.0));
        m.w.provs.get_mut(&y).unwrap().neighbours.push((x, 10.0));
    }
    let v = View {
        w: &m.w,
        ours: HashMap::new(),
        heading: BTreeSet::new(),
        lines: BTreeSet::new(),
    };
    let land = enemy_land(&v);
    // holding 11 and 22 leaves 12, 13 their way back over 23: none cut; holding 23 too cuts their 3
    let b: BTreeSet<ProvId> = [11, 22].into_iter().collect();
    let cut: f64 = cut_off(&v, &land, &b).iter().map(|x| x.1).sum();
    let b2: BTreeSet<ProvId> = [11, 22, 23].into_iter().collect();
    let cut2: f64 = cut_off(&v, &land, &b2).iter().map(|x| x.1).sum();
    assert!(cut2 >= 3.0 && cut2 > cut, "{cut} {cut2}");
}

#[test]
fn without_the_per_province_enemy_read_only_battle_rescues_go_and_the_row_names_it() {
    let mut m = front();
    m.div("res", 4, false, 0);
    m.w.enemy_at = None;
    let (a, cp, mut mem) = (
        Allocation::default(),
        ControlParams::default(),
        Memory::default(),
    );
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    assert!(d.intents.is_empty());
    assert!(d.rows.iter().any(|r| r["kind"] == "micro_unread"));
}

/// A war bed: every fast division marched under its army's arrow, so 107 drives were declined
/// "no fast division in time". The mobile army's fast divisions out of battle are taken off the
/// march for a drive; a marching fast division of another army is not.
#[test]
fn the_mobile_armys_marching_fast_divisions_drive_and_another_armys_do_not() {
    let mut m = gap_front();
    for k in 0..4 {
        let i = m.div(&format!("pz{k}"), 1, true, 1);
        m.w.divs[i].heading = Some(2);
    }
    m.div("line2", 2, false, 1);
    m.div("line3", 3, false, 1);
    m.enemy(11, 0.0);
    m.enemy(12, 3.0);
    m.enemy(13, 3.0);
    m.enemy(21, 0.0);
    m.enemy(22, 0.0);
    let a = Allocation::default();
    // not a mobile army: the marching armour is not taken
    let (cp0, mut mem0) = (ControlParams::default(), Memory::default());
    let d0 = decide(&m.w, &a, &OpIntents::new(), &cp0, &mut mem0, DAY0);
    assert!(intent_of(&d0, "pz0").is_none(), "{:?}", d0.intents);
    assert!(d0
        .rows
        .iter()
        .any(|r| r["kind"] == "micro_declined" && r["why"] == "no_fast_division_in_time"));
    // the mobile army's: it drives through the gap to the junction
    let mut cp = ControlParams::default();
    cp.mobile.insert("G".into(), "A".into());
    let mut mem = Memory::default();
    let d = decide(&m.w, &a, &OpIntents::new(), &cp, &mut mem, DAY0);
    for k in 0..4 {
        let (it, cause) =
            intent_of(&d, &format!("pz{k}")).unwrap_or_else(|| panic!("pz{k}: {:?}", d.rows));
        assert_eq!(*it, Intent::Exploit { to: 22 }, "{cause}");
    }
}

/// A closed pocket is reduced at once by the divisions around it, marching ones too; the mobile
/// army's fast divisions beside it are not taken (they go on to the next junction).
#[test]
fn a_pocket_is_reduced_by_the_marching_infantry_around_it_and_not_by_the_mobile_armour() {
    let mut m = ringed();
    for (id, at) in [("s", 2), ("w", 11), ("e", 13)] {
        let i = m.div(id, at, false, 1);
        m.w.divs[i].heading = Some(at);
    }
    m.div("pz", 2, true, 1);
    m.enemy(12, 2.0);
    let mut cp = ControlParams::default();
    cp.mobile.insert("G".into(), "A".into());
    let mut mem = Memory::default();
    let d = decide(
        &m.w,
        &Allocation::default(),
        &OpIntents::new(),
        &cp,
        &mut mem,
        DAY0,
    );
    for id in ["s", "w", "e"] {
        let (it, cause) = intent_of(&d, id).unwrap_or_else(|| panic!("{id} attacks: {:?}", d.rows));
        assert_eq!(*it, Intent::Exploit { to: 12 });
        assert!(cause.starts_with("micro:reduce:"), "{cause}");
    }
    assert!(
        intent_of(&d, "pz").is_none_or(|x| !x.1.starts_with("micro:reduce")),
        "{:?}",
        d.intents
    );
}
