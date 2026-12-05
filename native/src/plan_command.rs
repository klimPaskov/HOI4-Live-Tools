//! One commander decision for the army groups (builder 274, 5 Dec 2026).
//!
//! Root cause it closes (pr6b, 1938.09.24-10.02): two steps chose a field marshal for the same
//! game group two days apart. The volunteers step had just formed the Spain force's group
//! ("Army Group 2", renamed Condor), the `group_marshals` step saw a group without a field
//! marshal and gave it the best free one (Rundstedt, skill 4, the plan's marshal of the main
//! force), and the volunteers step then promoted its own named marshal (Leeb, skill 3, 40
//! command power) and replaced Rundstedt, who led nothing for the rest of the leg.
//!
//! The decision, for every step that puts a field marshal on a group:
//! - a group is either the main force or a side force (the plan's volunteers force: its armies
//!   are a `volunteers[].form`'s armies, or it carries the form's group name). The side force's
//!   marshal is the volunteers step's choice alone (the plan names him in
//!   `form.group.field_marshal`); `group_marshals` leaves it to that step, and when the form
//!   names nobody it gets the LEAST fit free field marshal (no promotion), so the best ones stay
//!   free for the main force;
//! - the vacant groups are filled largest first, so the best free field marshal goes to the
//!   group that leads the most divisions;
//! - an incumbent is kept unless the newcomer is better by a whole skill level (the game's own
//!   step of a commander's worth), plus another level when the newcomer must first be promoted
//!   (PROMOTE_LEADER_CP_COST command power); anything less does not pay for what the change
//!   resets (the field marshal's share of his armies' experience, FIELD_MARSHAL_XP_RATIO, and
//!   the plan's planning built under him). A row the read does not show is never replaced.

use serde_json::Value;

use super::{list, strings, text};

/// One skill level in [`fitness`] units.
const LEVEL: i64 = 10;

/// The plan's volunteers row whose force the game army group `group` is: its name is the
/// form's group name, or every army in it is one of the form's armies; pure.
pub(super) fn volunteer_row<'a>(plan: &'a Value, roster: &Value, group: &str) -> Option<&'a Value> {
    let members: Vec<&str> = list(roster, "armies")
        .iter()
        .filter(|a| a["army_group"].as_str() == Some(group))
        .map(|a| text(&a["army"]))
        .collect();
    list(plan, "volunteers").iter().find(|row| {
        if !row["form"].is_object() {
            return false;
        }
        let armies: Vec<&str> = list(&row["form"], "armies")
            .iter()
            .map(|a| text(&a["army"]))
            .filter(|a| !a.is_empty())
            .collect();
        let name = text(&row["form"]["group"]["name"]);
        (!name.is_empty() && name == group)
            || (!members.is_empty() && members.iter().all(|m| armies.contains(m)))
    })
}

/// The field marshals the plan names for a volunteers row's group, in order.
pub(super) fn volunteer_marshals(row: &Value) -> Vec<String> {
    strings(&row["form"]["group"], "field_marshal")
}

/// A field marshal's worth for a group: skill, then planning and logistics (what he lends his
/// armies); pure.
pub(super) fn fitness(c: &Value) -> i64 {
    let n = |k: &str| c[k].as_i64().unwrap_or(0);
    n("skill") * LEVEL + n("planning") + n("logistics")
}

/// Keep the incumbent, or replace him with the candidate: (replace, why); pure.
pub(super) fn keep_or_replace(
    incumbent: Option<&Value>,
    candidate: Option<&Value>,
    promotes: bool,
) -> (bool, String) {
    let (Some(inc), Some(cand)) = (incumbent, candidate) else {
        return (
            false,
            "plan_command: kept, the read does not show both leaders (no recorded gain)".into(),
        );
    };
    let gain = fitness(cand) - fitness(inc);
    let margin = LEVEL + if promotes { LEVEL } else { 0 };
    if gain > margin {
        (
            true,
            format!(
                "plan_command: replaced, {} worth {} over {} worth {} (gain {gain} > margin {margin})",
                text(&cand["name"]),
                fitness(cand),
                text(&inc["name"]),
                fitness(inc)
            ),
        )
    } else {
        (
            false,
            format!(
                "plan_command: kept, {} worth {} against {} worth {} (gain {gain} <= margin {margin})",
                text(&inc["name"]),
                fitness(inc),
                text(&cand["name"]),
                fitness(cand)
            ),
        )
    }
}

/// The least fit free field marshal (no promotion) outside `skip`, for a side force; pure.
pub(super) fn least_fit_free_marshal(
    rows: &[Value],
    tag: &str,
    skip: &dyn Fn(&str) -> bool,
) -> Option<String> {
    super::plan_formations::free_commanders(rows, tag)
        .into_iter()
        .filter(|c| super::plan_formations::is_field_marshal(c))
        .filter(|c| c["visible_when"].is_null())
        .filter(|c| !skip(text(&c["name"])))
        .min_by_key(|c| fitness(c))
        .map(|c| text(&c["name"]).to_string())
        .filter(|n| !n.is_empty())
}

/// The first field marshal of a main-force group among the plan's `listed` names and every free
/// field marshal: the fittest free one; at equal fitness one who is a field marshal already (no
/// promotion bought), then the plan's order. None when the read shows none of them; pure.
pub(super) fn fittest_first_marshal(
    rows: &[Value],
    tag: &str,
    listed: &[String],
    skip: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let order = |n: &str| listed.iter().position(|l| l == n).unwrap_or(listed.len());
    super::plan_formations::free_commanders(rows, tag)
        .into_iter()
        .filter(|c| c["visible_when"].is_null())
        .filter(|c| !skip(text(&c["name"])))
        .filter(|c| {
            listed.iter().any(|l| l == text(&c["name"]))
                || super::plan_formations::is_field_marshal(c)
        })
        .max_by_key(|c| {
            (
                fitness(c),
                super::plan_formations::is_field_marshal(c),
                std::cmp::Reverse(order(text(&c["name"]))),
            )
        })
        .map(|c| text(&c["name"]).to_string())
        .filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fm(name: &str, skill: i64, planning: i64, logistics: i64) -> Value {
        json!({"name": name, "skill": skill, "planning": planning, "logistics": logistics})
    }

    #[test]
    fn the_spain_group_is_the_volunteers_force_before_and_after_its_rename() {
        // pr6b 1938.09.24.13: "Army Group 2" holds Legion Condor and Legion Condor II, not yet
        // renamed Condor (the rename came 09.24.16)
        let plan = json!({"volunteers": [{"id": "vol_spain_land", "form": {
            "armies": [{"army": "Legion Condor"}, {"army": "Legion Condor II"}],
            "group": {"name": "Condor", "field_marshal": ["Wilhelm Ritter von Leeb"]}}}]});
        let roster = json!({"armies": [
            {"army": "Legion Condor", "army_group": "Army Group 2"},
            {"army": "Legion Condor II", "army_group": "Army Group 2"},
            {"army": "Armee Pommern", "army_group": "Army Group 1"},
            {"army": "Armee Mitte", "army_group": "Army Group 1"}]});
        let row = volunteer_row(&plan, &roster, "Army Group 2").unwrap();
        assert_eq!(volunteer_marshals(row), vec!["Wilhelm Ritter von Leeb"]);
        assert!(volunteer_row(&plan, &roster, "Condor").is_some());
        assert!(volunteer_row(&plan, &roster, "Army Group 1").is_none());
    }

    #[test]
    fn no_replacement_without_a_recorded_gain() {
        // pr6b state 1938.10.02: Rundstedt 4/4/2, Leeb 3/2/2: Leeb never replaces Rundstedt
        let rundstedt = fm("Gerd von Rundstedt", 4, 4, 2);
        let leeb = fm("Wilhelm Ritter von Leeb", 3, 2, 2);
        let (replace, why) = keep_or_replace(Some(&rundstedt), Some(&leeb), true);
        assert!(!replace, "{why}");
        assert!(why.starts_with("plan_command: kept"), "{why}");
        // equal skill, one more planning point: no change either
        let (replace, _) = keep_or_replace(Some(&leeb), Some(&fm("x", 3, 3, 2)), false);
        assert!(!replace);
        // an unread incumbent is never replaced
        assert!(!keep_or_replace(None, Some(&rundstedt), false).0);
        // two whole levels better, already a field marshal: replaced, with the gain written
        let (replace, why) = keep_or_replace(Some(&fm("weak", 1, 1, 1)), Some(&rundstedt), false);
        assert!(replace && why.contains("gain"), "{why}");
    }

    use super::super::{plan_military, State, Tools};
    use crate::error::Result;
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct Game {
        replies: HashMap<&'static str, Value>,
        actions: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if args.get("request_id").is_some() {
                self.actions
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(self.replies.get(name).cloned().unwrap_or_else(|| json!({})))
        }
    }
    fn leader(name: &str, promote: bool, skill: i64) -> Value {
        json!({"name": name, "id": format!("GER_{name}"), "assigned_to": null,
            "listed_in_panel_or_assigned": true, "available": true,
            "promotion_needed_for_group": promote, "skill": skill, "traits": []})
    }
    fn pr6b_plan() -> Value {
        json!({"war": {"me": "GER"},
            "operations": [{"id": "op_poland", "marshals": ["Gerd von Rundstedt", "Fedor von Bock"]}],
            "volunteers": [{"id": "vol_spain_land", "form": {
                "armies": [{"army": "Legion Condor"}, {"army": "Legion Condor II"}],
                "group": {"name": "Condor", "field_marshal": ["Wilhelm Ritter von Leeb"], "promote": true}}}]})
    }

    #[test]
    fn the_volunteers_group_is_never_led_twice_in_a_row() {
        // pr6b 1938.09.24.08: 'army group without a field marshal: Army Group 2 (2 divisions)
        // led by field marshal Gerd von Rundstedt', then 09.26 Leeb -> Condor. Now the
        // group_marshals step leaves the volunteers' group to the volunteers step.
        let tools = Game {
            replies: [
                ("hoi4_armies", json!({"armies": [
                    {"army": "Legion Condor", "division_count": 1, "army_group": "Army Group 2"},
                    {"army": "Legion Condor II", "division_count": 1, "army_group": "Army Group 2"},
                    {"army": "Armee Pommern", "division_count": 18, "army_group": "Army Group 1"}],
                    "army_groups": [{"army_group": "Army Group 2", "field_marshal": null},
                                    {"army_group": "Army Group 1", "field_marshal": "Fedor von Bock"}]})),
                ("hoi4_commanders", json!({"commanders": [
                    leader("Gerd von Rundstedt", false, 4),
                    leader("Wilhelm Ritter von Leeb", true, 3)]})),
            ]
            .into_iter()
            .collect(),
            actions: RefCell::new(Vec::new()),
        };
        let mut st = State::default();
        let out =
            plan_military::group_marshal_step(&mut st, &tools, &pr6b_plan(), "l", 1000).unwrap();
        assert!(out.is_none(), "{out:?}");
        assert!(tools.actions.borrow().is_empty());
    }

    #[test]
    fn the_best_free_field_marshal_goes_to_the_largest_group() {
        // two vacant groups: the main force (40 divisions) and a volunteers group naming nobody
        let mut plan = pr6b_plan();
        plan["volunteers"][0]["form"]["group"]["field_marshal"] = json!([]);
        plan["operations"][0]["marshals"] = json!([]);
        let tools = Game {
            replies: [
                (
                    "hoi4_armies",
                    json!({"armies": [
                    {"army": "Legion Condor", "division_count": 1, "army_group": "Army Group 2"},
                    {"army": "Legion Condor II", "division_count": 1, "army_group": "Army Group 2"},
                    {"army": "Armee Nord", "division_count": 18, "army_group": "Army Group 3"},
                    {"army": "Armee Süd", "division_count": 22, "army_group": "Army Group 3"}],
                    "army_groups": [{"army_group": "Army Group 2", "field_marshal": null},
                                    {"army_group": "Army Group 3", "field_marshal": null}]}),
                ),
                (
                    "hoi4_commanders",
                    json!({"commanders": [
                    leader("Wilhelm Ritter von Leeb", false, 3),
                    leader("Gerd von Rundstedt", false, 4)]}),
                ),
            ]
            .into_iter()
            .collect(),
            actions: RefCell::new(Vec::new()),
        };
        let mut st = State::default();
        let out = plan_military::group_marshal_step(&mut st, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("Army Group 3 (40 divisions) led by field marshal Gerd von Rundstedt"),
            "{out}"
        );
        // the side force, next day, gets the least fit free one (Leeb), never Rundstedt again
        let (_, args) = tools.actions.borrow().last().cloned().unwrap();
        assert_eq!(args["general"], json!("Gerd von Rundstedt"));
        let rows = [leader("Wilhelm Ritter von Leeb", false, 3)];
        assert_eq!(
            least_fit_free_marshal(&rows, "GER", &|_| false).as_deref(),
            Some("Wilhelm Ritter von Leeb")
        );
    }

    #[test]
    fn the_largest_group_gets_the_fittest_and_no_promotion_beside_an_equal_field_marshal() {
        // 1.20.1 common/characters/GER.txt at 1936: Bock 4/4/3 (general), Rundstedt 4/4/2
        // (general), Mackensen 4/3/3 (field marshal); plan ag_ost marshal [Bock, Rundstedt, Leeb]
        let row = |n: &str, promote: bool, s: i64, p: i64, l: i64| {
            json!({"name": n, "id": format!("GER_{n}"), "assigned_to": null,
                "listed_in_panel_or_assigned": true, "available": true,
                "promotion_needed_for_group": promote, "skill": s, "planning": p,
                "logistics": l, "traits": []})
        };
        let listed: Vec<String> = ["Bock", "Rundstedt", "Leeb"].map(String::from).to_vec();
        let rows = [
            row("Mackensen", false, 4, 3, 3),
            row("Rundstedt", true, 4, 4, 2),
            row("Bock", true, 4, 4, 3),
            row("Leeb", true, 3, 2, 2),
        ];
        assert_eq!(
            fittest_first_marshal(&rows, "GER", &listed, &|_| false).as_deref(),
            Some("Bock")
        );
        // Bock gone: Rundstedt and Mackensen are equal (46): the field marshal, no promotion
        let skip = |n: &str| n == "Bock";
        assert_eq!(
            fittest_first_marshal(&rows, "GER", &listed, &skip).as_deref(),
            Some("Mackensen")
        );
    }

    #[test]
    fn the_side_force_takes_the_least_fit_free_field_marshal() {
        let row = |n: &str, s: i64| {
            json!({"name": n, "id": format!("GER_{n}"), "assigned_to": null,
                "listed_in_panel_or_assigned": true, "available": true,
                "promotion_needed_for_group": false, "skill": s, "traits": []})
        };
        let rows = [row("Rundstedt", 4), row("Leeb", 3)];
        assert_eq!(
            least_fit_free_marshal(&rows, "GER", &|_| false).as_deref(),
            Some("Leeb")
        );
    }
}
