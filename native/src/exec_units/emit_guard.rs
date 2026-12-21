//! THE GROUP-PLAN GUARD AT THE EMIT (one place, every order): while an army group's plan stands
//! (its front is in the armies read, or our group front was sent and not refused), no order may
//! move or re-plan an army of that group. Earlier fixes stopped single rules (per-army holds,
//! transfers, reshaping, per-army executes); each passed its replay, and another rule undid the
//! group live (ten beds). The guard stops the whole class where the orders leave, whatever rule
//! made them: an order it refuses is a fault row `blocked_beside_group_plan` naming the order
//! and the cause string of the rule that made it.
//!
//! What passes for an army of such a group is a short explicit list: the group's own front,
//! offensive (whole or per root), execute and mode (orders whose `army` is the group itself);
//! a group join that names only armies in no group; orders that name no army (an army made from
//! unassigned divisions in a state). Everything else naming such an army is refused.
//!
//! [`blocked`] is public so every producer of army orders (the tick's plan lanes too) can put
//! its orders through the same rule.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::control::{Ledger, SentState};
use super::core_draft::{GameHour, Order, Picture};

/// The armies read's group facts the guard decides on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupFacts {
    /// army -> its army group
    pub group_of: BTreeMap<String, String>,
    /// army groups whose plan stands: a front in the read, or our group front sent and not refused
    pub planned: BTreeSet<String>,
    /// every army group's name (an order whose `army` is a group is the group's own)
    pub groups: BTreeSet<String>,
    /// divisions an operation claims to close, wall or reduce its pocket: a move of only these
    /// passes (the pocket's own orders, by division id; nothing else of the group)
    pub pocket_claimed: BTreeSet<String>,
    /// the armies that attack on their own front and arrow (a group's mobile army on the main
    /// axis): their own front, offensive and plan orders pass beside their group's holding plan,
    /// and the group's own offensive and distribute, which would order their divisions too, do not
    pub attacking: BTreeSet<String>,
    /// each group's mobile army on the main axis: the detaches of its gathering (fast divisions
    /// in from its group's other armies, line divisions out to them) and its own front,
    /// offensive and execute pass beside the group's plan
    pub mobile: BTreeSet<String>,
    /// divisions standing on a part of our land cut off from the rest (a stretch): a detach of
    /// only these into an army of their own passes beside their group's plan (the stretch's
    /// holder is formed from what stands there; the group's front would spread them away)
    pub cut_off: BTreeSet<String>,
    /// divisions the allocation holds on a border (its hold tasks: never a front's or an
    /// operation's claim): a move or a detach of only these, into no planned group's army,
    /// passes beside their group's plan (the cover a border needs is not the group's line)
    pub hold_cover: BTreeSet<String>,
}

impl GroupFacts {
    /// From an armies read body (`hoi4_armies`), and the groups whose front we sent (not refused).
    pub fn from_armies(body: &Value, sent_fronts: &BTreeSet<String>) -> GroupFacts {
        let mut f = GroupFacts::default();
        for a in body["armies"].as_array().into_iter().flatten() {
            if let (Some(n), Some(g)) = (a["army"].as_str(), a["army_group"].as_str()) {
                f.group_of.insert(n.to_string(), g.to_string());
                f.groups.insert(g.to_string());
            }
        }
        for g in body["army_groups"].as_array().into_iter().flatten() {
            let Some(name) = g["army_group"].as_str() else {
                continue;
            };
            f.groups.insert(name.to_string());
            if g["plan"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|o| o["kind"] == "front")
            {
                f.planned.insert(name.to_string());
            }
        }
        for g in sent_fronts {
            if f.groups.contains(g) {
                f.planned.insert(g.clone());
            }
        }
        f
    }

    /// The row the lane publishes for every other producer (`units:group_plans`).
    pub fn json(&self) -> Value {
        json!({"group_of": self.group_of, "planned": self.planned, "groups": self.groups, "pocket_claimed": self.pocket_claimed, "attacking": self.attacking, "mobile": self.mobile, "cut_off": self.cut_off, "hold_cover": self.hold_cover})
    }

    /// From the row the units lane publishes (`units:group_plans`): what another producer (the
    /// tick's lanes) reads to put its army orders through [`check`].
    pub fn from_published(v: &Value) -> GroupFacts {
        let set = |k: &str| {
            v[k].as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect::<BTreeSet<String>>()
        };
        GroupFacts {
            group_of: v["group_of"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(a, g)| Some((a.clone(), g.as_str()?.to_string())))
                .collect(),
            planned: set("planned"),
            groups: set("groups"),
            pocket_claimed: set("pocket_claimed"),
            attacking: set("attacking"),
            mobile: set("mobile"),
            cut_off: set("cut_off"),
            hold_cover: set("hold_cover"),
        }
    }

    /// From the lane's picture and ledger.
    pub fn of(pic: &Picture, ledger: &Ledger) -> GroupFacts {
        let sent: BTreeSet<String> = ledger
            .sent
            .iter()
            .filter(|(_, s)| !matches!(s.state, SentState::Refused(_)))
            .filter_map(|(k, _)| {
                k.strip_prefix("group:")?
                    .strip_suffix("|front")
                    .map(str::to_string)
            })
            .collect();
        pic.body("armies")
            .map(|b| GroupFacts::from_armies(b, &sent))
            .unwrap_or_default()
    }
}

/// The armies an order names (army, source, target, into, armies).
fn named(args: &Value) -> Vec<String> {
    let mut out: Vec<String> = ["army", "source", "target", "into"]
        .iter()
        .filter_map(|k| args[*k].as_str().map(str::to_string))
        .collect();
    out.extend(
        args["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_string)),
    );
    out
}

/// Why this order may not go beside a standing group plan, or None when it may.
pub fn blocked(tool: &str, args: &Value, f: &GroupFacts) -> Option<(String, String)> {
    let names = named(args);
    // a pocket's own move: every division it names is claimed by an operation for its pocket
    if tool == "hoi4_army_move" {
        let divs: Vec<&str> = args["divisions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str())
            .collect();
        if !divs.is_empty() && divs.iter().all(|d| f.pocket_claimed.contains(*d)) {
            return None;
        }
    }
    // NO FORMATION ORDERED BY BOTH (owner, "Attack width": attacks are army-level, the group
    // front only holds): an attacking army's own front, offensive and plan pass; the group's own
    // offensive and distribute, which would order the attacking army's divisions too, are refused
    // while one of its armies attacks on its own
    if let Some(a) = args["army"].as_str() {
        if (f.attacking.contains(a) || f.mobile.contains(a))
            && matches!(
                tool,
                "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan"
            )
        {
            return None;
        }
        if f.groups.contains(a) {
            let own_attack = f
                .attacking
                .iter()
                .find(|x| f.group_of.get(*x).is_some_and(|g| g == a));
            let orders_them = tool == "hoi4_army_offensive"
                || (tool == "hoi4_army_plan" && args["distribute"] == json!(true));
            if let (Some(x), true) = (own_attack, orders_them) {
                return Some((x.clone(), a.to_string()));
            }
        }
    }
    // THE MOBILE ARMY GATHERS FROM EVERY ARMY NOT ATTACKING ELSEWHERE (a live war: twelve fast
    // divisions massed in an army of the group covering another border because only detaches
    // inside one group could pass): a detach with the operation's mobile army at one end (the
    // structure pass's mobile plan; it moves no division in battle, none another operation claims
    // and none a state's hold need keeps) is the one reshaping that passes beside a group's plan
    // A CUT-OFF PART KEEPS WHAT STANDS ON IT: a detach of only divisions standing there, into an
    // army of their own (no `into`) or into the part's holder outside any group, forms or feeds
    // the part's holder out of a group whose plan stands
    let into_free = args["into"]
        .as_str()
        .is_none_or(|x| !f.group_of.contains_key(x) && !f.groups.contains(x));
    // THE COVER IS NOT THE GROUP'S LINE (a war bed: the allocation held 9-10 divisions of a
    // planned group's armies on the guarantor's border for a month and none moved; 1 stood when
    // the war came): a move or detach of only divisions the allocation holds on a border, into no
    // army of a planned group, passes
    if matches!(tool, "hoi4_army_move" | "hoi4_army_detach") && into_free {
        let divs: Vec<&str> = args["divisions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str())
            .collect();
        if !divs.is_empty() && divs.iter().all(|d| f.hold_cover.contains(*d)) {
            return None;
        }
    }
    if tool == "hoi4_army_detach" && into_free {
        let divs: Vec<&str> = args["divisions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str())
            .collect();
        if !divs.is_empty() && divs.iter().all(|d| f.cut_off.contains(*d)) {
            return None;
        }
    }
    if tool == "hoi4_army_detach" {
        if let (Some(a), Some(into)) = (args["army"].as_str(), args["into"].as_str()) {
            if f.mobile.contains(a) || f.mobile.contains(into) {
                return None;
            }
        }
    }
    // the group's own orders: front, offensive (whole or per root), execute and mode
    if let Some(a) = args["army"].as_str() {
        if f.groups.contains(a)
            && matches!(
                tool,
                "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan"
            )
        {
            return None;
        }
    }
    // a group join or creation naming only armies in no group
    if tool == "hoi4_army_group_create" {
        let bad = args["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str())
            .find(|a| f.group_of.get(*a).is_some_and(|g| f.planned.contains(g)));
        return bad.map(|a| (a.to_string(), f.group_of[a].clone()));
    }
    names.iter().find_map(|a| {
        f.group_of
            .get(a)
            .filter(|g| f.planned.contains(*g))
            .map(|g| (a.clone(), g.clone()))
    })
}

/// THE INVARIANT FOR ANY PRODUCER: may an order of `tool` with `args` from `source` go beside the
/// standing group plans published in `published` (the units lane's `units:group_plans` row)?
/// `Ok(())` passes; `Err(reason)` is the refusal to write as a `blocked_beside_group_plan` row.
/// A player's own explicit tool call (`source == "player"`) is never blocked; nothing published
/// (no row yet) blocks nothing.
pub fn check(tool: &str, args: &Value, source: &str, published: &Value) -> Result<(), String> {
    if source == "player" || published.is_null() {
        return Ok(());
    }
    match blocked(tool, args, &GroupFacts::from_published(published)) {
        None => Ok(()),
        Some((army, group)) => Err(format!("{army} is in {group}, whose plan stands: {tool} from {source} is refused (only the group's own orders go)")),
    }
}

/// Refuses at the emit every order that would move or re-plan an army of a group whose plan
/// stands; each refused order is a fault row and its ledger row is closed as refused (the same
/// cause is not proposed again). Returns the orders that pass.
pub fn guard(
    orders: Vec<Order>,
    f: &GroupFacts,
    ledger: &mut Ledger,
    hour: GameHour,
    records: &mut Vec<Value>,
) -> Vec<Order> {
    let mut pass = Vec::with_capacity(orders.len());
    for o in orders {
        // the tool's own argument rules first: an order the server would refuse for its
        // arguments never leaves the lane (a fault row names it; tests fail on the row)
        if let Err(e) = crate::arg_check::check(&o.tool, &o.args) {
            for s in ledger.sent.values_mut().filter(|s| s.order_id == o.id) {
                s.state = SentState::Refused("invalid_arguments_at_emit".into());
            }
            records.push(json!({"kind": "fault", "fault": "invalid_arguments_at_emit", "code": "invalid_arguments_at_emit", "hour": hour,
                "rule": o.cause, "order": {"tool": o.tool, "args": o.args, "id": o.id},
                "reason": format!("the tool's argument rules refuse this order ({}): it is not sent", e.message)}));
            continue;
        }
        let Some((army, group)) = blocked(&o.tool, &o.args, f) else {
            pass.push(o);
            continue;
        };
        for s in ledger.sent.values_mut().filter(|s| s.order_id == o.id) {
            s.state = SentState::Refused("blocked_beside_group_plan".into());
        }
        records.push(json!({"kind": "fault", "fault": "blocked_beside_group_plan", "code": "blocked_beside_group_plan", "hour": hour,
            "army": army, "group": group, "rule": o.cause, "order": {"tool": o.tool, "args": o.args, "id": o.id},
            "reason": format!("{army} is in {group}, whose plan stands: an order moving or re-planning it is refused at the emit (only the group's own orders go)")}));
    }
    pass
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> GroupFacts {
        let body = json!({"armies": [{"army": "A1", "army_group": "G1"}, {"army": "A2", "army_group": "G1"}, {"army": "B1", "army_group": "G2"}, {"army": "C1"}],
            "army_groups": [{"army_group": "G1", "plan": [{"kind": "front", "id": 1}]}, {"army_group": "G2", "plan": []}]});
        GroupFacts::from_armies(&body, &BTreeSet::new())
    }

    /// A war bed: the allocation held divisions of a planned group's armies on the guarantor's
    /// border for a month and none moved. A move or detach of only hold divisions, into no planned
    /// group's army, passes; one naming a division the hold does not own, or into the group, not.
    #[test]
    fn a_border_holds_divisions_move_beside_their_groups_plan() {
        let mut f = facts();
        f.hold_cover = ["h1".to_string(), "h2".to_string()].into_iter().collect();
        assert!(blocked(
            "hoi4_army_move",
            &json!({"army": "A1", "divisions": ["h1", "h2"], "province_id": 5, "hold": true}),
            &f
        )
        .is_none());
        assert!(blocked(
            "hoi4_army_detach",
            &json!({"army": "A1", "divisions": ["h1"], "into": "C1"}),
            &f
        )
        .is_none());
        assert!(
            blocked(
                "hoi4_army_move",
                &json!({"army": "A1", "divisions": ["h1", "x9"], "province_id": 5}),
                &f
            )
            .is_some(),
            "a division not held on a border"
        );
        assert!(
            blocked(
                "hoi4_army_detach",
                &json!({"army": "C1", "divisions": ["h1"], "into": "A2"}),
                &f
            )
            .is_some(),
            "into a planned group's army"
        );
        let back = GroupFacts::from_published(&f.json());
        assert_eq!(back.hold_cover, f.hold_cover, "published and read back");
    }

    #[test]
    fn only_the_groups_own_orders_pass_for_its_armies() {
        let f = facts();
        for (tool, args) in [
            ("hoi4_army_front", json!({"army": "A1"})),
            ("hoi4_army_offensive", json!({"army": "A2", "state_id": 10})),
            ("hoi4_army_plan", json!({"army": "A1", "execute": false})),
            (
                "hoi4_army_detach",
                json!({"army": "C1", "into": "A1", "divisions": []}),
            ),
            ("hoi4_army_merge", json!({"source": "A2", "target": "C1"})),
            ("hoi4_army_move", json!({"army": "A1", "divisions": []})),
            ("hoi4_army_group_create", json!({"armies": ["A1", "C1"]})),
            ("hoi4_army_fallback", json!({"army": "A2", "states": [1]})),
        ] {
            assert!(blocked(tool, &args, &f).is_some(), "{tool} {args}");
        }
        for (tool, args) in [
            ("hoi4_army_front", json!({"army": "G1"})),
            (
                "hoi4_army_offensive",
                json!({"army": "G1", "state_id": 10, "root": 3}),
            ),
            ("hoi4_army_plan", json!({"army": "G1", "execute": true})),
            (
                "hoi4_army_group_create",
                json!({"armies": ["C1"], "group": "G1"}),
            ),
            ("hoi4_army_front", json!({"army": "B1"})),
            ("hoi4_army_merge", json!({"source": "C1", "target": "B1"})),
            ("hoi4_army_create", json!({"state_id": 5})),
        ] {
            assert!(blocked(tool, &args, &f).is_none(), "{tool} {args}");
        }
        // a pocket's own move passes for exactly the divisions claimed for it
        let mut fc = facts();
        fc.pocket_claimed = ["d1".to_string(), "d2".to_string()].into_iter().collect();
        assert!(blocked(
            "hoi4_army_move",
            &json!({"army": "A1", "divisions": ["d1", "d2"], "province_id": 7}),
            &fc
        )
        .is_none());
        assert!(blocked(
            "hoi4_army_move",
            &json!({"army": "A1", "divisions": ["d1", "d3"], "province_id": 7}),
            &fc
        )
        .is_some());
        assert!(blocked(
            "hoi4_army_move",
            &json!({"army": "A1", "divisions": [], "province_id": 7}),
            &fc
        )
        .is_some());
        assert!(blocked(
            "hoi4_army_detach",
            &json!({"army": "A1", "divisions": ["d1"], "into": "C1"}),
            &fc
        )
        .is_some());
        // a group front sent and not refused makes the plan stand before the read shows it
        let body = json!({"armies": [{"army": "B1", "army_group": "G2"}], "army_groups": [{"army_group": "G2", "plan": []}]});
        let f = GroupFacts::from_armies(&body, &["G2".to_string()].into_iter().collect());
        assert!(blocked("hoi4_army_front", &json!({"army": "B1"}), &f).is_some());
    }

    /// An order the tool's own argument rules refuse never leaves the lane: a fault row names it
    /// (the move without its state's id that a campaign game sent 119 times).
    #[test]
    fn an_order_the_tool_refuses_for_its_arguments_is_not_sent() {
        let f = GroupFacts::default();
        let order = |id: &str, args: Value| Order {
            id: id.into(),
            lane: "units",
            tool: "hoi4_army_move".into(),
            args,
            objects: vec![],
            cause: "defend:man".into(),
            value: 1.0,
            expect: None,
            undoes: vec![],
        };
        let mut l = Ledger::default();
        let mut rows = vec![];
        let out = guard(
            vec![
                order(
                    "bad",
                    json!({"army": "C1", "divisions": ["d1"], "province_id": 7, "hold": true}),
                ),
                order(
                    "good",
                    json!({"army": "C1", "divisions": ["d1"], "state_id": 3, "province_id": 7, "hold": true}),
                ),
            ],
            &f,
            &mut l,
            5,
            &mut rows,
        );
        assert_eq!(
            out.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["good"]
        );
        assert!(
            rows.iter()
                .any(|r| r["fault"] == "invalid_arguments_at_emit" && r["order"]["id"] == "bad"),
            "{rows:?}"
        );
    }
}

#[cfg(test)]
mod attack_width_tests {
    use super::*;

    /// The mobile army gathers and orders its own line beside the group's plan: a detach with it at
    /// one end passes, in its group or across groups (a cover gives fast divisions to the axis), as
    /// do its own front and offensive; a detach between two other armies, a merge, or another
    /// army's own front stay refused.
    #[test]
    fn the_mobile_army_gathers_its_groups_fast_divisions_beside_the_groups_plan() {
        let body = json!({"armies": [{"army": "A1", "army_group": "G1"}, {"army": "A2", "army_group": "G1"}, {"army": "C1"}],
            "army_groups": [{"army_group": "G1", "plan": [{"kind": "front", "id": 1}]}]});
        let mut f = GroupFacts::from_armies(&body, &BTreeSet::new());
        let into = json!({"army": "A2", "divisions": ["d1"], "into": "A1"});
        assert!(
            blocked("hoi4_army_detach", &into, &f).is_some(),
            "no mobile army: refused as before"
        );
        f.mobile.insert("A1".into());
        assert!(
            blocked("hoi4_army_detach", &into, &f).is_none(),
            "fast divisions into the mobile army"
        );
        assert!(
            blocked(
                "hoi4_army_detach",
                &json!({"army": "A1", "divisions": ["d2"], "into": "A2"}),
                &f
            )
            .is_none(),
            "line divisions out of it"
        );
        assert!(
            blocked(
                "hoi4_army_detach",
                &json!({"army": "A1", "divisions": ["d2"], "into": "C1"}),
                &f
            )
            .is_none(),
            "line out to an army of the operation in no group"
        );
        assert!(
            blocked(
                "hoi4_army_detach",
                &json!({"army": "A2", "divisions": ["d3"], "into": "C1"}),
                &f
            )
            .is_some(),
            "between two other armies: refused"
        );
        assert!(
            blocked(
                "hoi4_army_merge",
                &json!({"source": "A2", "target": "A1"}),
                &f
            )
            .is_some(),
            "no merge"
        );
        assert!(blocked("hoi4_army_front", &json!({"army": "A1"}), &f).is_none());
        assert!(blocked(
            "hoi4_army_offensive",
            &json!({"army": "A1", "state_id": 10}),
            &f
        )
        .is_none());
        assert!(
            blocked("hoi4_army_front", &json!({"army": "A2"}), &f).is_some(),
            "the group's other armies hold by its front"
        );
        let back = GroupFacts::from_published(&f.json());
        assert!(back.mobile.contains("A1"));
    }

    /// No formation is ordered by both: a group's mobile army attacks with its own front,
    /// offensive and execute beside its group's holding plan; the group's own offensive and
    /// distribute are refused while it does; the group's front (its holding) still goes; the
    /// other armies of the group stay under the group plan.
    #[test]
    fn an_attacking_army_takes_its_own_orders_and_the_group_no_longer_orders_its_divisions() {
        let mut f = GroupFacts::default();
        for a in ["Army 2", "Army 3"] {
            f.group_of.insert(a.into(), "Army Group 3".into());
        }
        f.groups.insert("Army Group 3".into());
        f.planned.insert("Army Group 3".into());
        f.attacking.insert("Army 2".into());
        assert_eq!(
            blocked(
                "hoi4_army_offensive",
                &json!({"army": "Army 2", "state_id": 16, "states": [16, 18]}),
                &f
            ),
            None
        );
        assert_eq!(
            blocked(
                "hoi4_army_front",
                &json!({"army": "Army 2", "state_id": 15}),
                &f
            ),
            None
        );
        assert_eq!(
            blocked(
                "hoi4_army_plan",
                &json!({"army": "Army 2", "execute": true}),
                &f
            ),
            None
        );
        assert!(
            blocked(
                "hoi4_army_offensive",
                &json!({"army": "Army Group 3", "state_id": 16}),
                &f
            )
            .is_some(),
            "the group no longer attacks"
        );
        assert!(blocked(
            "hoi4_army_plan",
            &json!({"army": "Army Group 3", "distribute": true}),
            &f
        )
        .is_some());
        assert_eq!(
            blocked("hoi4_army_front", &json!({"army": "Army Group 3"}), &f),
            None,
            "the group still holds"
        );
        assert!(
            blocked(
                "hoi4_army_offensive",
                &json!({"army": "Army 3", "state_id": 16}),
                &f
            )
            .is_some(),
            "a holding army stays under the group"
        );
        // without an attacking army the group attacks as before
        f.attacking.clear();
        assert_eq!(
            blocked(
                "hoi4_army_offensive",
                &json!({"army": "Army Group 3", "state_id": 16}),
                &f
            ),
            None
        );
        let back = GroupFacts::from_published(&{
            let mut g = f.clone();
            g.attacking.insert("Army 2".into());
            g.json()
        });
        assert!(back.attacking.contains("Army 2"));
    }
}
