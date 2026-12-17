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
            let Some(name) = g["army_group"].as_str() else { continue };
            f.groups.insert(name.to_string());
            if g["plan"].as_array().into_iter().flatten().any(|o| o["kind"] == "front") {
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
        json!({"group_of": self.group_of, "planned": self.planned, "groups": self.groups, "pocket_claimed": self.pocket_claimed})
    }

    /// From the row the units lane publishes (`units:group_plans`): what another producer (the
    /// tick's lanes) reads to put its army orders through [`check`].
    pub fn from_published(v: &Value) -> GroupFacts {
        let set = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect::<BTreeSet<String>>();
        GroupFacts {
            group_of: v["group_of"].as_object().into_iter().flatten().filter_map(|(a, g)| Some((a.clone(), g.as_str()?.to_string()))).collect(),
            planned: set("planned"),
            groups: set("groups"),
            pocket_claimed: set("pocket_claimed"),
        }
    }

    /// From the lane's picture and ledger.
    pub fn of(pic: &Picture, ledger: &Ledger) -> GroupFacts {
        let sent: BTreeSet<String> = ledger
            .sent
            .iter()
            .filter(|(_, s)| !matches!(s.state, SentState::Refused(_)))
            .filter_map(|(k, _)| k.strip_prefix("group:")?.strip_suffix("|front").map(str::to_string))
            .collect();
        pic.body("armies").map(|b| GroupFacts::from_armies(b, &sent)).unwrap_or_default()
    }
}

/// The armies an order names (army, source, target, into, armies).
fn named(args: &Value) -> Vec<String> {
    let mut out: Vec<String> = ["army", "source", "target", "into"].iter().filter_map(|k| args[*k].as_str().map(str::to_string)).collect();
    out.extend(args["armies"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string)));
    out
}

/// Why this order may not go beside a standing group plan, or None when it may.
pub fn blocked(tool: &str, args: &Value, f: &GroupFacts) -> Option<(String, String)> {
    let names = named(args);
    // a pocket's own move: every division it names is claimed by an operation for its pocket
    if tool == "hoi4_army_move" {
        let divs: Vec<&str> = args["divisions"].as_array().into_iter().flatten().filter_map(|d| d.as_str()).collect();
        if !divs.is_empty() && divs.iter().all(|d| f.pocket_claimed.contains(*d)) {
            return None;
        }
    }
    // the group's own orders: front, offensive (whole or per root), execute and mode
    if let Some(a) = args["army"].as_str() {
        if f.groups.contains(a) && matches!(tool, "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan") {
            return None;
        }
    }
    // a group join or creation naming only armies in no group
    if tool == "hoi4_army_group_create" {
        let bad = args["armies"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).find(|a| f.group_of.get(*a).is_some_and(|g| f.planned.contains(g)));
        return bad.map(|a| (a.to_string(), f.group_of[a].clone()));
    }
    names
        .iter()
        .find_map(|a| f.group_of.get(a).filter(|g| f.planned.contains(*g)).map(|g| (a.clone(), g.clone())))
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
pub fn guard(orders: Vec<Order>, f: &GroupFacts, ledger: &mut Ledger, hour: GameHour, records: &mut Vec<Value>) -> Vec<Order> {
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

    #[test]
    fn only_the_groups_own_orders_pass_for_its_armies() {
        let f = facts();
        for (tool, args) in [
            ("hoi4_army_front", json!({"army": "A1"})),
            ("hoi4_army_offensive", json!({"army": "A2", "state_id": 10})),
            ("hoi4_army_plan", json!({"army": "A1", "execute": false})),
            ("hoi4_army_detach", json!({"army": "C1", "into": "A1", "divisions": []})),
            ("hoi4_army_merge", json!({"source": "A2", "target": "C1"})),
            ("hoi4_army_move", json!({"army": "A1", "divisions": []})),
            ("hoi4_army_group_create", json!({"armies": ["A1", "C1"]})),
            ("hoi4_army_fallback", json!({"army": "A2", "states": [1]})),
        ] {
            assert!(blocked(tool, &args, &f).is_some(), "{tool} {args}");
        }
        for (tool, args) in [
            ("hoi4_army_front", json!({"army": "G1"})),
            ("hoi4_army_offensive", json!({"army": "G1", "state_id": 10, "root": 3})),
            ("hoi4_army_plan", json!({"army": "G1", "execute": true})),
            ("hoi4_army_group_create", json!({"armies": ["C1"], "group": "G1"})),
            ("hoi4_army_front", json!({"army": "B1"})),
            ("hoi4_army_merge", json!({"source": "C1", "target": "B1"})),
            ("hoi4_army_create", json!({"state_id": 5})),
        ] {
            assert!(blocked(tool, &args, &f).is_none(), "{tool} {args}");
        }
        // a pocket's own move passes for exactly the divisions claimed for it
        let mut fc = facts();
        fc.pocket_claimed = ["d1".to_string(), "d2".to_string()].into_iter().collect();
        assert!(blocked("hoi4_army_move", &json!({"army": "A1", "divisions": ["d1", "d2"], "province_id": 7}), &fc).is_none());
        assert!(blocked("hoi4_army_move", &json!({"army": "A1", "divisions": ["d1", "d3"], "province_id": 7}), &fc).is_some());
        assert!(blocked("hoi4_army_move", &json!({"army": "A1", "divisions": [], "province_id": 7}), &fc).is_some());
        assert!(blocked("hoi4_army_detach", &json!({"army": "A1", "divisions": ["d1"], "into": "C1"}), &fc).is_some());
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
                order("bad", json!({"army": "C1", "divisions": ["d1"], "province_id": 7, "hold": true})),
                order("good", json!({"army": "C1", "divisions": ["d1"], "state_id": 3, "province_id": 7, "hold": true})),
            ],
            &f,
            &mut l,
            5,
            &mut rows,
        );
        assert_eq!(out.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), vec!["good"]);
        assert!(rows.iter().any(|r| r["fault"] == "invalid_arguments_at_emit" && r["order"]["id"] == "bad"), "{rows:?}");
    }
}
