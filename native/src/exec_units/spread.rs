//! Every army stands where its job is, at peace as at war: an army with a share of a border no war
//! line takes (a neighbour at peace, a hostile one, the start line of a planned attack) holds that
//! share with its own front along it (`hoi4_army_front`, `against` the neighbours across, its
//! own states), so the game spreads its divisions along the line; an army with no border share
//! whose stack is past what its state's supply carries waits in depth (`hoi4_army_area_defense`
//! over the stack's state and its own neighbours whose supply is not past). One row a game day per
//! army (`army_line_day`: its line, its divisions by state, the largest stack with that state's
//! supply margin, exercising or why not) and one fault a game day per state whose stack is past its
//! supply (`stack_past_supply`, with what this pass did about it).
//!
//! Supply is read, never a fixed number: a state's carry is the supply lane's `supply:axes` row
//! (divisions it carries beyond those standing; negative: past), else the read divisions' mean
//! supply there (below full: past). A state with neither is UNKNOWN: named in the rows and never
//! a reason to stack (no depth order rests on it either).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::control::{self, Ledger, Sent, SentState, LANE};
use super::core_draft::{GameHour, Order, DAY};
use super::front::{FrontModel, Relation};
use super::world::{StateId, World};

/// A day: an applied line stands; another is drawn only when the world no longer shows it.
const SETTLE: GameHour = DAY;
/// The most states one area defence takes (the tool's own bound, `hoi4_army_area_defense`).
const AREA_STATES: usize = 8;
/// Mean supply below full by more than this reads as past what the state carries (a read
/// rounding margin, not a play rule).
const SUPPLY_EPS: f64 = 1e-3;

/// What a state's supply says about the divisions standing in it.
#[derive(Clone, Debug, PartialEq)]
pub struct StateSupply {
    pub divisions: usize,
    /// the supply lane's carry beyond those standing (negative: past), when its row names the state
    pub carry: Option<i64>,
    /// the mean supply (0..1) of the read divisions there, when any is read
    pub mean: Option<f64>,
}

impl StateSupply {
    /// Past what the state carries: the carry when known, else the divisions' supply below full
    /// (two or more divisions: a stack). None: UNKNOWN (neither read).
    pub fn past(&self) -> Option<bool> {
        match (self.carry, self.mean) {
            (Some(c), _) => Some(c < 0),
            (None, Some(s)) => Some(self.divisions >= 2 && s < 1.0 - SUPPLY_EPS),
            (None, None) => None,
        }
    }
    fn json(&self) -> Value {
        json!({"divisions": self.divisions, "carry": self.carry, "supply_mean": self.mean, "past": self.past(),
            "input": if self.carry.is_some() { "supply:axes" } else if self.mean.is_some() { "division supply" } else { "UNKNOWN" }})
    }
}

/// The supply of every own state an own division stands in. Pure.
pub fn state_supply(w: &World) -> BTreeMap<StateId, StateSupply> {
    let mut n: BTreeMap<StateId, (usize, f64, usize)> = BTreeMap::new();
    for d in w.divs.iter() {
        let Some(s) = d.state else { continue };
        let e = n.entry(s).or_default();
        e.0 += 1;
        if d.read {
            e.1 += d.supply;
            e.2 += 1;
        }
    }
    n.into_iter()
        .map(|(s, (k, sum, read))| {
            let carry = w
                .supply_axes
                .values()
                .filter_map(|m| m.get(&s).copied().flatten())
                .min();
            (
                s,
                StateSupply {
                    divisions: k,
                    carry,
                    mean: (read > 0).then_some(sum / read as f64),
                },
            )
        })
        .collect()
}

/// The army's divisions on none of its front orders (0 when it has no front: nothing to be on). Pure.
pub fn loose(a: &super::world::Army) -> usize {
    let on: usize = a
        .orders
        .iter()
        .filter(|o| o.kind == "front")
        .map(|o| o.divisions as usize)
        .sum();
    if a.orders.iter().any(|o| o.kind == "front") {
        a.divs.len().saturating_sub(on)
    } else {
        0
    }
}

/// The own border states no war line takes, with the neighbours across each (any relation but
/// war: those are the war lines' in `lines`). Pure.
pub fn other_border(w: &World, m: &FrontModel) -> BTreeMap<StateId, BTreeSet<String>> {
    let war = super::lines::hostile_border(m);
    let mut out: BTreeMap<StateId, BTreeSet<String>> = BTreeMap::new();
    for g in m.segments.iter().filter(|g| {
        g.relation != Relation::War && !war.contains(&g.own_state) && w.is_own(g.own_state)
    }) {
        out.entry(g.own_state).or_default().insert(g.tag.clone());
    }
    out
}

/// The pass: lines for the armies no other rule ordered this pass (`named`), depth for stacks past
/// supply, the day rows and the faults.
pub fn lines_everywhere(
    w: &World,
    m: &FrontModel,
    ledger: &mut Ledger,
    hour: GameHour,
    named: &BTreeSet<String>,
) -> (Vec<Order>, Vec<Value>) {
    let day = hour / DAY;
    let mut orders = Vec::new();
    let mut records = Vec::new();
    let border = other_border(w, m);
    let (share, _) =
        super::lines::border_shares_over(w, m, &BTreeSet::new(), border.keys().copied().collect());
    let supply = state_supply(w);
    // what this pass did per army (for the rows)
    let mut did: BTreeMap<String, Value> = BTreeMap::new();
    for a in w.armies.iter().filter(|a| !a.divs.is_empty()) {
        let mine: BTreeSet<StateId> = share.get(&a.name).cloned().unwrap_or_default();
        let largest = a
            .states
            .iter()
            .max_by_key(|(s, n)| (**n, std::cmp::Reverse(**s)))
            .map(|(s, n)| (*s, *n));
        let why_not = if !w.unassigned.is_empty() {
            // the layout folds loose divisions into armies first: a line drawn while the armies
            // form holds the structure that brings each to its general's limit
            Some("the layout still folds loose divisions into armies")
        } else if named.contains(&a.name) {
            Some("another rule ordered this army this pass")
        } else if a.executing {
            Some("its plan executes")
        } else if a.limit > 0 && a.divs.len() > a.limit as usize {
            // its structure is settled first: a line would hold the detach that brings it to its
            // general's limit (a planned army is never reshaped)
            Some("over its general's limit: its structure first")
        } else if a.group.is_some() {
            // a grouped army stands by its group (an operation's armies, a group's cover): the
            // group's lines and holds place it (a cover in a mixed group stands with no plan)
            Some("its group places it")
        } else if a.orders.iter().any(|o| o.kind == "front") && loose(a) == 0 {
            Some("its line stands")
        } else {
            None
        };
        if let Some(why) = why_not {
            did.insert(a.name.clone(), json!({"chosen": "none", "why": why}));
            continue;
        }
        if !mine.is_empty() {
            let tags: BTreeSet<&String> = mine
                .iter()
                .filter_map(|s| border.get(s))
                .flatten()
                .collect();
            let key = format!("army:{}|front", a.name);
            // A LINE STANDS ONLY WITH ITS DIVISIONS ON IT (a chain36 game: Army 2's front Verified,
            // 16 of its 20 divisions on no root, stacked where they were deployed, 548 days answered
            // "its line stands"): the game walks a division to a front only when it is on that
            // order, so divisions on none (joined since, taken off by another order) are put on the
            // standing roots by the same front again (the tool draws no second root over them)
            let off = loose(a);
            let redraw = a.orders.iter().any(|o| o.kind == "front");
            let cause = if redraw {
                format!("line:loose{off}:day{day}")
            } else {
                format!("line:front:day{day}")
            };
            if !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
                did.insert(
                    a.name.clone(),
                    json!({"chosen": "wait", "why": "its line was sent and waits for the read"}),
                );
                continue;
            }
            let against: Value = if tags.len() == 1 {
                json!(tags.iter().next().unwrap())
            } else {
                json!(tags)
            };
            let args = json!({"army": a.name, "against": against, "own_states": mine.iter().take(64).collect::<Vec<_>>()});
            let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
            ledger.sent.insert(
                key,
                Sent {
                    hour,
                    cause: cause.clone(),
                    state: SentState::Pending,
                    order_id: id.clone(),
                },
            );
            let why = if redraw {
                format!("{} has {off} of its {} divisions on no front: its standing line over {} states takes them, so they walk to it", a.name, a.divs.len(), mine.len())
            } else {
                format!("{} holds its share of the border ({} states) against {}: its divisions stand along it, not in one state",
                    a.name, mine.len(), tags.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(","))
            };
            records.push(json!({"kind": "battle_line", "hour": hour, "chosen": "hoi4_army_front", "args": args,
                "line": if redraw { "border_share_loose" } else { "border_share" }, "loose": off,
                "largest": largest.map(|(s, n)| json!({"state": s, "divisions": n, "supply": supply.get(&s).map(StateSupply::json)})), "reason": why}));
            did.insert(
                a.name.clone(),
                json!({"chosen": "hoi4_army_front", "states": mine, "loose": off}),
            );
            orders.push(Order {
                id,
                lane: LANE,
                tool: "hoi4_army_front".into(),
                args,
                objects: vec![format!("army:{}", a.name)],
                cause,
                value: 3.0,
                expect: None,
                undoes: vec![],
            });
            continue;
        }
        // no border share: depth, only for a stack past its state's supply
        let Some((st, _)) = largest else { continue };
        let here = supply.get(&st);
        if here.and_then(StateSupply::past) != Some(true) {
            did.insert(a.name.clone(), json!({"chosen": "none", "why": match here.and_then(StateSupply::past) {
                None => "no border share; its stack's supply is UNKNOWN (no depth order rests on it)",
                _ => "no border share; its stack is within its state's supply",
            }}));
            continue;
        }
        // the stack's state and its own neighbours not past their supply, the emptiest first
        let mut near: Vec<StateId> = w
            .adj
            .get(&st)
            .into_iter()
            .flatten()
            .copied()
            .filter(|s| w.is_own(*s) && supply.get(s).and_then(StateSupply::past) != Some(true))
            .collect();
        near.sort_by_key(|s| (supply.get(s).map_or(0, |x| x.divisions), *s));
        if near.is_empty() {
            did.insert(a.name.clone(), json!({"chosen": "none", "why": "no border share; no own neighbour of its stack has supply to spare"}));
            continue;
        }
        let states: Vec<StateId> = std::iter::once(st).chain(near).take(AREA_STATES).collect();
        let key = format!("army:{}|area", a.name);
        let cause = format!("depth:{states:?}");
        if !ledger.may_send_judged_by_world(&key, &cause, hour, SETTLE) {
            did.insert(
                a.name.clone(),
                json!({"chosen": "wait", "why": "its depth order was sent and waits for the read"}),
            );
            continue;
        }
        let args = json!({"army": a.name, "states": states});
        let id = format!("u:{hour}:{:016x}", control::fxhash(&key));
        ledger.sent.insert(
            key,
            Sent {
                hour,
                cause: cause.clone(),
                state: SentState::Pending,
                order_id: id.clone(),
            },
        );
        records.push(json!({"kind": "battle_line", "hour": hour, "chosen": "hoi4_army_area_defense", "args": args, "line": "depth",
            "supply": here.map(StateSupply::json),
            "reason": format!("{} stands {} divisions in state {st}, past its supply, on no border: it waits in depth over {} states with supply", a.name, a.states[&st], states.len())}));
        did.insert(
            a.name.clone(),
            json!({"chosen": "hoi4_army_area_defense", "states": states}),
        );
        orders.push(Order {
            id,
            lane: LANE,
            tool: "hoi4_army_area_defense".into(),
            args,
            objects: vec![format!("army:{}", a.name)],
            cause,
            value: 3.0,
            expect: None,
            undoes: vec![],
        });
    }
    // THE DAY ROWS: per army its line, its divisions by state, the largest stack and its supply
    for a in w.armies.iter().filter(|a| !a.divs.is_empty()) {
        if ledger
            .gate
            .get(&format!("line_day:{}", a.name))
            .is_some_and(|d| d.0 == day)
        {
            continue;
        }
        ledger
            .gate
            .insert(format!("line_day:{}", a.name), (day, 0, 0));
        let largest = a
            .states
            .iter()
            .max_by_key(|(s, n)| (**n, std::cmp::Reverse(**s)))
            .map(|(s, n)| (*s, *n));
        let fronts: Vec<Value> = a.orders.iter().filter(|o| o.kind == "front").map(|o| json!({"id": o.id, "states": o.states, "divisions": o.divisions, "on_line": o.on_line})).collect();
        records.push(json!({"kind": "army_line_day", "hour": hour, "army": a.name, "group": a.group, "divisions": a.divs.len(), "on_no_front": loose(a),
            "share": share.get(&a.name), "fronts": fronts, "by_state": a.states,
            "largest": largest.map(|(s, n)| json!({"state": s, "divisions": n, "supply": supply.get(&s).map(StateSupply::json)})),
            "this_pass": did.get(&a.name),
            // the exercise is the tick's exercise lane: this lane reads no exercise state
            "exercise": {"exercising": Value::Null, "why": "UNKNOWN: the army read carries no exercise state; the exercise lane's own rows say"}}));
    }
    // a state past its supply: one fault a day, with what this pass did about the armies in it
    for (s, sup) in supply.iter().filter(|(_, x)| x.past() == Some(true)) {
        if ledger
            .gate
            .get(&format!("stack_past:{s}"))
            .is_some_and(|d| d.0 == day)
        {
            continue;
        }
        ledger.gate.insert(format!("stack_past:{s}"), (day, 0, 0));
        let armies: Vec<Value> = w
            .armies
            .iter()
            .filter(|a| a.states.get(s).is_some_and(|n| *n > 0))
            .map(|a| json!({"army": a.name, "divisions": a.states[s], "answer": did.get(&a.name)}))
            .collect();
        records.push(json!({"kind": "fault", "fault": "stack_past_supply", "hour": hour, "state": s, "supply": sup.json(), "armies": armies,
            "reason": "more divisions stand in this state than its supply carries"}));
    }
    (orders, records)
}

#[cfg(test)]
mod tests {
    use super::super::front::Segment;
    use super::super::world::{Army, Div, PlanOrder, StateInfo};
    use super::*;

    fn seg(base: &Segment, own: StateId, tag: &str, relation: Relation) -> Segment {
        let mut g = base.clone();
        g.key = format!("{own}:{tag}");
        g.own_state = own;
        g.tag = tag.into();
        g.relation = relation;
        g
    }

    /// Own states 1..=9 (state 5 interior, beside 1..4 and 6..9); armies (name, state, divisions,
    /// supply of each division).
    fn world(armies: &[(&str, StateId, usize, f64)]) -> World {
        let mut w = World {
            player: Some("GER".into()),
            ..Default::default()
        };
        for s in 1..=9 {
            w.states.insert(
                s,
                StateInfo {
                    id: s,
                    owner: Some("GER".into()),
                    controller: Some("GER".into()),
                    ..Default::default()
                },
            );
        }
        for s in [1, 2, 3, 4, 6, 7, 8, 9] {
            w.adj.entry(5).or_default().insert(s);
            w.adj.entry(s).or_default().insert(5);
        }
        for (k, (name, st, n, sup)) in armies.iter().enumerate() {
            let mut a = Army {
                name: name.to_string(),
                ..Default::default()
            };
            for _ in 0..*n {
                let i = w.divs.len();
                w.divs.push(Div {
                    id: format!("{name}/{i}"),
                    army: Some(name.to_string()),
                    state: Some(*st),
                    read: true,
                    supply: *sup,
                    ..Default::default()
                });
                a.divs.push(i);
                *a.states.entry(*st).or_default() += 1;
            }
            w.armies.push(a);
            w.army_index.insert(name.to_string(), k);
        }
        w
    }

    /// Places on the map: the POL border states 1..3 west, the FRA ones 7..8 east, 5 between.
    fn centres(w: &mut World) {
        for (s, x, z) in [
            (1, 0.0, 0.0),
            (2, 1.0, 0.0),
            (3, 2.0, 0.0),
            (5, 5.0, 5.0),
            (7, 10.0, 0.0),
            (8, 11.0, 0.0),
        ] {
            w.state_centre.insert(s, (x, z));
        }
    }

    /// The live stack, cut down: at peace two months before a planned war, armies stacked in one
    /// state of the attack's border (POL: states 1..3) and of a hold (FRA: 7..8), a third army in
    /// the interior. Every army gets a front along its own share of those borders (the shares
    /// cover the border, none shared), its day row, and the state read below full supply its
    /// fault. A day later, the lines read back, nothing is resent.
    #[test]
    fn armies_at_peace_stand_on_their_lines_not_in_one_state() {
        let base = FrontModel::build(
            &super::super::synth::line(2, 10, 3.0),
            &Default::default(),
            &Default::default(),
            &super::super::odds::GroundRules::vanilla(),
        );
        let b = base.segments[0].clone();
        let mut m = FrontModel::default();
        for (own, tag) in [(1, "POL"), (2, "POL"), (3, "POL"), (7, "FRA"), (8, "FRA")] {
            m.segments.push(seg(&b, own, tag, Relation::Peace));
        }
        let mut w = world(&[("A", 1, 24, 0.8), ("B", 7, 20, 1.0), ("C", 5, 22, 1.0)]);
        centres(&mut w);
        let mut ledger = Ledger::default();
        let (orders, recs) = lines_everywhere(&w, &m, &mut ledger, 1000, &BTreeSet::new());
        let front = |army: &str| {
            orders
                .iter()
                .find(|o| o.tool == "hoi4_army_front" && o.args["army"] == army)
                .map(|o| o.args.clone())
        };
        let fa = front("A").expect("A's line");
        assert_eq!(fa["against"], "POL");
        let fb = front("B").expect("B's line");
        assert_eq!(fb["against"], "FRA");
        let fc =
            front("C").expect("the interior army relieves part of a border: a line, not a stack");
        let mut covered: Vec<u64> = [&fa, &fb, &fc]
            .iter()
            .flat_map(|f| {
                f["own_states"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_u64().unwrap())
            })
            .collect();
        covered.sort_unstable();
        assert_eq!(
            covered,
            vec![1, 2, 3, 7, 8],
            "every border state in exactly one army's line"
        );
        for a in ["A", "B", "C"] {
            assert!(
                recs.iter()
                    .any(|r| r["kind"] == "army_line_day" && r["army"] == a),
                "{a}'s day row"
            );
        }
        let faults: Vec<u64> = recs
            .iter()
            .filter(|r| r["fault"] == "stack_past_supply")
            .map(|r| r["state"].as_u64().unwrap())
            .collect();
        assert_eq!(faults, vec![1], "state 1 reads below full supply");
        // the next day: the game shows the lines; nothing is sent again
        for s in ledger.sent.values_mut() {
            s.state = SentState::Applied;
        }
        for (i, f) in [(0, &fa), (1, &fb), (2, &fc)] {
            let st: Vec<StateId> = f["own_states"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as StateId)
                .collect();
            let n = w.armies[i].divs.len() as u32;
            w.armies[i].orders.push(PlanOrder {
                id: i as i64,
                kind: "front".into(),
                states: st,
                divisions: n,
                ..Default::default()
            });
        }
        let (again, recs2) = lines_everywhere(&w, &m, &mut ledger, 1000 + DAY, &BTreeSet::new());
        assert!(again.is_empty(), "{again:?}");
        assert!(recs2.iter().any(|r| r["kind"] == "army_line_day"
            && r["army"] == "A"
            && r["this_pass"]["why"] == "its line stands"));
        // A LINE STANDS ONLY WITH ITS DIVISIONS ON IT (chain36 fd9d9670: Army 2's front Verified,
        // 16 of 20 divisions on no root): 5 new divisions join A, on none of its fronts; the same
        // line goes again the next day and takes them, with the count in its row; once they are on
        // it, nothing more
        for _ in 0..5 {
            let i = w.divs.len();
            w.divs.push(Div {
                id: format!("A/{i}"),
                army: Some("A".into()),
                state: Some(1),
                read: true,
                supply: 1.0,
                ..Default::default()
            });
            w.armies[0].divs.push(i);
        }
        let (take, recs3) = lines_everywhere(&w, &m, &mut ledger, 1000 + 2 * DAY, &BTreeSet::new());
        let o = take
            .iter()
            .find(|o| o.args["army"] == "A")
            .expect("A's loose divisions are put on its line");
        assert_eq!(
            (o.tool.as_str(), &o.args["own_states"]),
            ("hoi4_army_front", &fa["own_states"]),
            "the same line, not a new one"
        );
        assert!(
            take.iter().all(|o| o.args["army"] == "A"),
            "B and C have every division on their lines: {take:?}"
        );
        let row = recs3
            .iter()
            .find(|r| r["kind"] == "battle_line" && r["args"]["army"] == "A")
            .unwrap();
        assert_eq!(
            (row["line"].as_str(), row["loose"].as_u64()),
            (Some("border_share_loose"), Some(5))
        );
        assert!(recs3
            .iter()
            .any(|r| r["kind"] == "army_line_day" && r["army"] == "A" && r["on_no_front"] == 5));
        for s in ledger.sent.values_mut() {
            s.state = SentState::Applied;
        }
        w.armies[0].orders[0].divisions = 29;
        let (none, _) = lines_everywhere(&w, &m, &mut ledger, 1000 + 3 * DAY, &BTreeSet::new());
        assert!(none.is_empty(), "{none:?}");
    }

    /// An army on no border share whose stack reads past its state's supply waits in depth over
    /// the stack's state and own neighbours with supply (never one past it); within supply it stays.
    #[test]
    fn a_stack_past_supply_off_the_border_waits_in_depth() {
        let base = FrontModel::build(
            &super::super::synth::line(2, 10, 3.0),
            &Default::default(),
            &Default::default(),
            &super::super::odds::GroundRules::vanilla(),
        );
        let b = base.segments[0].clone();
        let mut m = FrontModel::default();
        m.segments.push(seg(&b, 1, "POL", Relation::Peace));
        let mut w = world(&[("A", 1, 10, 0.7), ("C", 5, 22, 0.5)]);
        centres(&mut w);
        let mut ledger = Ledger::default();
        let (orders, recs) = lines_everywhere(&w, &m, &mut ledger, 1000, &BTreeSet::new());
        let depth = orders
            .iter()
            .find(|o| o.tool == "hoi4_army_area_defense")
            .expect("C into depth");
        assert_eq!(depth.args["army"], "C");
        let st: Vec<u64> = depth.args["states"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert_eq!(st[0], 5);
        assert!(
            st.len() > 1 && st.len() <= AREA_STATES && !st.contains(&1),
            "depth only into states with supply: {st:?}"
        );
        let mut faults: Vec<u64> = recs
            .iter()
            .filter(|r| r["fault"] == "stack_past_supply")
            .map(|r| r["state"].as_u64().unwrap())
            .collect();
        faults.sort_unstable();
        assert_eq!(faults, vec![1, 5]);
        // within supply: no depth order
        let w2 = world(&[("A", 1, 10, 1.0), ("C", 5, 22, 1.0)]);
        let (o2, _) = lines_everywhere(&w2, &m, &mut Ledger::default(), 1000, &BTreeSet::new());
        assert!(
            o2.iter().all(|o| o.tool != "hoi4_army_area_defense"),
            "{o2:?}"
        );
    }

    /// A border at war is the war lines' (`lines`): this pass draws nothing there; a state whose
    /// supply is unread is UNKNOWN and moves nothing.
    #[test]
    fn a_war_border_and_an_unread_supply_are_left_alone() {
        let base = FrontModel::build(
            &super::super::synth::line(2, 10, 3.0),
            &Default::default(),
            &Default::default(),
            &super::super::odds::GroundRules::vanilla(),
        );
        let b = base.segments[0].clone();
        let mut m = FrontModel::default();
        m.segments.push(seg(&b, 1, "POL", Relation::War));
        let mut w = world(&[("A", 1, 10, 1.0), ("C", 5, 12, 1.0)]);
        for d in w.divs.iter_mut().filter(|d| d.state == Some(5)) {
            d.read = false;
        }
        let mut ledger = Ledger::default();
        let (orders, recs) = lines_everywhere(&w, &m, &mut ledger, 50, &BTreeSet::new());
        assert!(orders.is_empty(), "{orders:?}");
        let c = recs
            .iter()
            .find(|r| r["kind"] == "army_line_day" && r["army"] == "C")
            .unwrap();
        assert_eq!(c["largest"]["supply"]["input"], "UNKNOWN");
        assert!(!recs.iter().any(|r| r["fault"] == "stack_past_supply"));
    }
}
