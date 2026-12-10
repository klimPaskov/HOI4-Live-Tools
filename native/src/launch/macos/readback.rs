//! Class C12 (10 Dec 2026): the readback verdicts of the affairs tools as pure functions, so that a readback which
//! disagrees with the action is reported not applied (Unchanged -> NotApplied) or diverged, never Verified. The
//! replay tests below hold readbacks recorded in live runs (c9/live game-actions receipts, values only).
use super::journal::Outcome;
use super::settle::Verdict;
use serde_json::{json, Value};

/// hoi4_politics_choose through the module (a law): the idea active = Reached; inside the settle window = Unknown;
/// the replaced law still active (or none was replaced) = Unchanged; else Diverged (the slot holds a third idea).
pub(super) fn politics_law(
    active: &[&str],
    idea: &str,
    replaced: Option<&str>,
    early: bool,
) -> Outcome {
    let detail = json!({"active_ideas": active, "replaced": replaced});
    if active.contains(&idea) {
        Outcome::Reached(detail)
    } else if early {
        Outcome::Unknown
    } else if replaced.is_none_or(|old| active.contains(&old)) {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Diverged(detail)
    }
}

/// hoi4_politics_choose by the UI: the idea held in a slot = Reached; the slot as before = Unchanged; else Diverged.
pub(super) fn politics_slot(current: Value, held_in_slot: Value, before: &Value) -> Outcome {
    let reached = !held_in_slot.is_null();
    let same = &current == before;
    let detail = json!({"current": current, "held_in_slot": held_in_slot});
    if reached {
        Outcome::Reached(detail)
    } else if same {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Diverged(detail)
    }
}

/// hoi4_officer_corps: a pick holds when the slot shows a spirit it did not show before; a listing (no taken_after)
/// changes nothing and is its own result; nothing seen = Unobservable (Unconfirmed, never Verified).
pub(super) fn officer_corps(seen: Option<Value>) -> Outcome {
    match seen {
        Some(v) if v.get("taken_after").is_some() => {
            if v["taken_after"] == json!(true) && v["taken_before"] != json!(true) {
                Outcome::Reached(json!({"tool": "officer_corps", "seen": v}))
            } else {
                Outcome::Diverged(json!({"tool": "officer_corps", "seen": v}))
            }
        }
        Some(v) => Outcome::Reached(json!({"tool": "officer_corps", "seen": v})),
        None => Outcome::Unobservable,
    }
}

/// A setting read back as a name (an occupation law, an army's name or commander): the wanted value = Reached; the
/// value as before the action = Unchanged (NotApplied); anything else = Diverged. `retry`: with no baseline (a retried
/// request) a value that is not the wanted one is Diverged, never Unchanged.
pub(super) fn setting(
    now: Option<&str>,
    wanted: &str,
    before: Option<&str>,
    retry: bool,
    detail: Value,
) -> Outcome {
    if now.is_some_and(|n| n.eq_ignore_ascii_case(wanted)) {
        Outcome::Reached(detail)
    } else if !retry && now == before {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Diverged(detail)
    }
}

/// hoi4_production_set on an existing line: the line's factories as asked = Reached (a line gone when 0 was asked =
/// Reached); the factories as before = Unchanged (Unknown inside the in-process settle window); another count =
/// Diverged; the line gone otherwise = Unknown (read again until the window ends).
pub(super) fn line_factories(
    now: Option<i32>,
    wanted: i32,
    before: i32,
    early: bool,
    detail: Value,
) -> Outcome {
    match now {
        Some(n) if n == wanted => Outcome::Reached(detail),
        Some(n) if n == before && early => Outcome::Unknown,
        Some(n) if n == before => Outcome::Unchanged(detail),
        Some(_) => Outcome::Diverged(detail),
        None if wanted == 0 => Outcome::Reached(detail),
        None => Outcome::Unknown,
    }
}

/// hoi4_army_rename: the new name standing = Reached; the old one still standing = Unchanged; neither = Diverged.
pub(super) fn renamed<S: AsRef<str>>(names: &[S], old: &str, new: &str, detail: Value) -> Outcome {
    if names.iter().any(|n| n.as_ref() == new) {
        Outcome::Reached(detail)
    } else if names.iter().any(|n| n.as_ref() == old) {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Diverged(detail)
    }
}

/// Which pure verdict each tool's settle uses and the test that replays a disagreeing readback through it
/// (scripts/readback_matrix.py reads this table for its test column; the test below checks every name exists).
/// review 1210 S1-4: an assignment read back by identity: every division wanted on an order (`want`: the ones moved
/// in and, for a distribution, its share already standing there) is in that order's own list now. Reached when all
/// are; Unchanged when none of the divisions moved in (`moved`) is on its order; some but not all: Unknown while
/// `early` (the game may still be running the commands), else Diverged. `short` names per order how many wanted
/// divisions its list does not hold.
pub(super) fn assigned(
    want: &std::collections::BTreeMap<i32, std::collections::BTreeSet<u64>>,
    moved: &std::collections::BTreeSet<u64>,
    now: &std::collections::BTreeMap<i32, std::collections::BTreeSet<u64>>,
    early: bool,
) -> (Option<Verdict>, Vec<Value>) {
    let mut short = Vec::new();
    let (mut all, mut moved_in) = (want.values().any(|d| !d.is_empty()), 0usize);
    for (order, divs) in want {
        let on = now.get(order);
        let held = |d: &u64| on.is_some_and(|s| s.contains(d));
        let missing = divs.iter().filter(|d| !held(d)).count();
        moved_in += divs.iter().filter(|d| moved.contains(d) && held(d)).count();
        if missing > 0 {
            all = false;
            short.push(json!({"order":order,"wanted":divs.len(),"missing":missing}));
        }
    }
    let verdict = if all {
        Some(Verdict::Reached)
    } else if moved_in == 0 {
        Some(Verdict::Unchanged)
    } else if early {
        None
    } else {
        Some(Verdict::Diverged)
    };
    (verdict, short)
}

/// review 1210 S2-1: a new path for an existing order, read back by the order's own line: changed from the line
/// before the post is Reached, the same line Unchanged, the order gone Diverged. The id never grows, so id growth
/// proves nothing here.
pub(super) fn path_set(before: &[i32], now: Option<&[i32]>) -> Verdict {
    match now {
        None => Verdict::Diverged,
        Some(n) if n == before => Verdict::Unchanged,
        Some(_) => Verdict::Reached,
    }
}

/// review 1210 S2-3: divisions moved by command: of the `sent` ones (not already there or on the way before the
/// call), most (at least half, at least one) now on the way or there is Reached; none is Unchanged; fewer than half
/// Diverged. A division that takes no order is named in the detail and does not hold the others back.
pub(super) fn moved(sent: usize, moved: usize) -> Verdict {
    if moved > 0 && moved * 2 >= sent {
        Verdict::Reached
    } else if moved == 0 {
        Verdict::Unchanged
    } else {
        Verdict::Diverged
    }
}

#[cfg(test)]
pub(super) const REPLAYED: &[(&str, &str)] = &[
    (
        "hoi4_politics_choose",
        "c12_replay_recorded_politics_readbacks_are_never_verified",
    ),
    (
        "hoi4_officer_corps",
        "c12_replay_recorded_officer_corps_readbacks_are_never_verified",
    ),
    (
        "hoi4_occupation_law",
        "c12_replay_recorded_setting_readbacks_are_never_verified",
    ),
    (
        "hoi4_army_commander",
        "c12_replay_recorded_setting_readbacks_are_never_verified",
    ),
    // shared verdicts tested where they live
    (
        "hoi4_army_exercise",
        "the_card_decides_whether_the_order_was_carried_out",
    ),
    ("hoi4_general_trait", "effect_maps_the_observed_flag"),
    ("hoi4_fleet_assign", "reserve_delete_assign_settlement"),
    ("hoi4_fleet_reserve", "reserve_delete_assign_settlement"),
    ("hoi4_fleet_delete", "reserve_delete_assign_settlement"),
    ("hoi4_fleet_merge", "merge_split_balance_settlement"),
    ("hoi4_fleet_split", "merge_split_balance_settlement"),
    ("hoi4_fleet_balance", "merge_split_balance_settlement"),
    (
        "hoi4_doctrine_adopt",
        "settle_compares_only_the_written_slot",
    ),
    ("hoi4_faction_create", "create_and_leave_settlement"),
    ("hoi4_faction_leave", "create_and_leave_settlement"),
    ("hoi4_faction_invite_accept", "answer_settlement"),
    ("hoi4_air_mission", "disband_hold_and_mission_settlement"),
    ("hoi4_air_hold", "disband_hold_and_mission_settlement"),
    (
        "hoi4_air_wing_disband",
        "disband_hold_and_mission_settlement",
    ),
    (
        "hoi4_air_rebase",
        "rebase_settlement_compares_only_base_and_destination",
    ),
    ("hoi4_air_wing_create", "create_plans_and_settlement"),
    ("hoi4_air_wing_split", "split_and_merge_plans"),
    ("hoi4_air_wing_merge", "split_and_merge_plans"),
    (
        "hoi4_production_set",
        "c12_a_line_whose_factories_did_not_change_is_not_applied",
    ),
    (
        "hoi4_army_rename",
        "c12_a_rename_that_left_the_old_name_is_not_applied",
    ),
    ("hoi4_mio_policy", "effect_maps_the_observed_flag"),
    ("hoi4_mio_design_team", "effect_maps_the_observed_flag"),
    ("hoi4_mio_line", "effect_maps_the_observed_flag"),
    ("hoi4_mio_trait", "effect_maps_the_observed_flag"),
    (
        "hoi4_decision_take",
        "decision_political_power_income_is_drift",
    ),
    ("hoi4_peace_take", "take_settles_only_on_the_score"),
    (
        "hoi4_peace_submit",
        "submit_settles_on_header_change_or_close",
    ),
    (
        "hoi4_special_project_stop",
        "special_stop_unassign_recruit_rules",
    ),
    (
        "hoi4_special_project_unassign",
        "special_stop_unassign_recruit_rules",
    ),
    (
        "hoi4_special_project_recruit",
        "special_stop_unassign_recruit_rules",
    ),
    (
        "hoi4_army_split",
        "split_requires_exact_new_army_from_the_source",
    ),
    (
        "hoi4_army_group_create",
        "group_create_needs_one_new_shared_group",
    ),
    (
        "hoi4_diplomacy_act",
        "c12_a_political_power_fall_alone_is_no_proof",
    ),
    (
        "hoi4_army_plan",
        "c12_an_assignment_met_by_count_before_the_post_is_not_verified",
    ),
    (
        "hoi4_army_front",
        "c12_a_front_path_that_left_the_order_unchanged_is_not_applied",
    ),
    (
        "hoi4_army_move",
        "c12_a_move_half_met_by_divisions_already_marching_is_not_verified",
    ),
];

#[cfg(test)]
mod tests {
    #[test]
    fn c12_a_move_half_met_by_divisions_already_marching_is_not_verified() {
        // two divisions, one already marching there before: only the other counts, and it did not move
        assert_eq!(moved(1, 0), Verdict::Unchanged);
        assert_eq!(moved(1, 1), Verdict::Reached);
        assert_eq!(moved(4, 2), Verdict::Reached);
        assert_eq!(moved(5, 2), Verdict::Diverged);
    }

    #[test]
    fn c12_a_front_path_that_left_the_order_unchanged_is_not_applied() {
        assert_eq!(path_set(&[1, 2, 3], Some(&[1, 2, 3])), Verdict::Unchanged);
        assert_eq!(path_set(&[1, 2, 3], Some(&[1, 2, 3, 4])), Verdict::Reached);
        assert_eq!(path_set(&[1, 2, 3], None), Verdict::Diverged);
    }

    #[test]
    fn c12_an_assignment_met_by_count_before_the_post_is_not_verified() {
        use std::collections::{BTreeMap, BTreeSet};
        // order 70 held 12 entries, 2 of them unmatched; 2 divisions (5, 6) are assigned: the count reads 12 at
        // once, but neither division is on the order: not applied
        let want = BTreeMap::from([(70, BTreeSet::from([5u64, 6]))]);
        let moved = BTreeSet::from([5u64, 6]);
        let before = BTreeMap::from([(70, (10u64..22).collect::<BTreeSet<u64>>())]);
        assert_eq!(
            assigned(&want, &moved, &before, false).0,
            Some(Verdict::Unchanged)
        );
        let half = BTreeMap::from([(70, BTreeSet::from([5u64, 10, 11]))]);
        assert_eq!(assigned(&want, &moved, &half, true).0, None);
        assert_eq!(
            assigned(&want, &moved, &half, false).0,
            Some(Verdict::Diverged)
        );
        let both = BTreeMap::from([(70, BTreeSet::from([5u64, 6, 10]))]);
        assert_eq!(
            assigned(&want, &moved, &both, false).0,
            Some(Verdict::Reached)
        );
        // a distribution's share standing there counts for Reached, never as a move
        let want = BTreeMap::from([(70, BTreeSet::from([1u64, 5]))]);
        let moved = BTreeSet::from([5u64]);
        let stood = BTreeMap::from([(70, BTreeSet::from([1u64]))]);
        assert_eq!(
            assigned(&want, &moved, &stood, false).0,
            Some(Verdict::Unchanged)
        );
    }

    use super::*;

    fn verified(o: &Outcome) -> bool {
        matches!(o, Outcome::Reached(_))
    }

    #[test]
    fn c12_replay_recorded_politics_readbacks_are_never_verified() {
        // live c9 (69 receipts: 37 NotApplied, 27 Diverged): GER_hjalmar_schacht asked, slot 3 shows
        // GER_franz_seldte, the idea held in no slot
        let before = json!("GER_franz_seldte");
        let o = politics_slot(json!("GER_franz_seldte"), Value::Null, &before);
        assert!(matches!(o, Outcome::Unchanged(_)));
        let o = politics_slot(json!("GER_fritz_todt"), Value::Null, &before);
        assert!(matches!(o, Outcome::Diverged(_)));
        assert!(verified(&politics_slot(json!("x"), json!(3), &before)));
        // s81b: a law read back inside the settle window is not yet a verdict; after it, the old law still active is
        // not applied, a third law diverged
        let act = ["limited_exports", "partial_economic_mobilisation"];
        assert!(matches!(
            politics_law(
                &act,
                "service_by_requirement",
                Some("limited_exports"),
                true
            ),
            Outcome::Unknown
        ));
        assert!(matches!(
            politics_law(
                &act,
                "service_by_requirement",
                Some("limited_exports"),
                false
            ),
            Outcome::Unchanged(_)
        ));
        assert!(matches!(
            politics_law(
                &act,
                "service_by_requirement",
                Some("volunteer_only"),
                false
            ),
            Outcome::Diverged(_)
        ));
        assert!(verified(&politics_law(
            &act,
            "limited_exports",
            None,
            false
        )));
    }

    #[test]
    fn c12_replay_recorded_officer_corps_readbacks_are_never_verified() {
        // live c9 (64 receipts, all Diverged): air:0 Independent Air Force, the slot taken before and after
        let taken = json!({"slot": "air:0", "spirit": "Independent Air Force", "taken_before": true,
            "taken_after": true, "verification": "gui_only"});
        assert!(matches!(officer_corps(Some(taken)), Outcome::Diverged(_)));
        let missed = json!({"slot": "army:1", "taken_before": false, "taken_after": false});
        assert!(matches!(officer_corps(Some(missed)), Outcome::Diverged(_)));
        assert!(matches!(officer_corps(None), Outcome::Unobservable));
        let picked = json!({"slot": "army:1", "taken_before": false, "taken_after": true});
        assert!(verified(&officer_corps(Some(picked))));
    }

    #[test]
    fn c12_replay_recorded_setting_readbacks_are_never_verified() {
        // live c9: occupation_law military_governor_occupation asked, secret_police_oversight read (13 NotApplied)
        let d = || json!({});
        let o = setting(
            Some("secret_police_oversight"),
            "military_governor_occupation",
            Some("secret_police_oversight"),
            false,
            d(),
        );
        assert!(matches!(o, Outcome::Unchanged(_)));
        let o = setting(
            Some("x_law"),
            "military_governor_occupation",
            Some("secret_police_oversight"),
            false,
            d(),
        );
        assert!(matches!(o, Outcome::Diverged(_)));
        // live c9: army_commander Gerd von Rundstedt on Army Group 2, commander null (2 NotApplied)
        let o = setting(None, "Gerd von Rundstedt", None, false, d());
        assert!(matches!(o, Outcome::Unchanged(_)));
        assert!(matches!(
            setting(None, "Gerd von Rundstedt", None, true, d()),
            Outcome::Diverged(_)
        ));
        assert!(verified(&setting(
            Some("gerd von rundstedt"),
            "Gerd von Rundstedt",
            None,
            false,
            d()
        )));
        // army_rename: the old name still standing = not applied
        let o = setting(
            Some("Armee Mitte"),
            "Armee Nord",
            Some("Armee Mitte"),
            false,
            d(),
        );
        assert!(matches!(o, Outcome::Unchanged(_)));
    }

    #[test]
    fn every_replayed_tool_names_a_test_that_exists() {
        let src = [
            include_str!("readback.rs"),
            include_str!("ui_action.rs"),
            include_str!("armies/exercise.rs"),
            include_str!("fleetops.rs"),
            include_str!("doctrine_act.rs"),
            include_str!("faction.rs"),
            include_str!("airact.rs"),
            include_str!("settle.rs"),
            include_str!("peace.rs"),
            include_str!("diplomacy.rs"),
        ]
        .concat();
        for (tool, test) in REPLAYED {
            assert!(tool.starts_with("hoi4_"), "{tool}");
            assert!(src.contains(&format!("fn {test}()")), "{tool}: {test}");
        }
    }

    #[test]
    fn c12_a_line_whose_factories_did_not_change_is_not_applied() {
        let d = || json!({});
        assert!(matches!(
            line_factories(Some(5), 10, 5, false, d()),
            Outcome::Unchanged(_)
        ));
        assert!(matches!(
            line_factories(Some(5), 10, 5, true, d()),
            Outcome::Unknown
        ));
        assert!(matches!(
            line_factories(Some(7), 10, 5, false, d()),
            Outcome::Diverged(_)
        ));
        assert!(matches!(
            line_factories(None, 10, 5, false, d()),
            Outcome::Unknown
        ));
        assert!(verified(&line_factories(Some(10), 10, 5, false, d())));
        assert!(verified(&line_factories(None, 0, 5, false, d())));
    }

    #[test]
    fn c12_a_rename_that_left_the_old_name_is_not_applied() {
        let names = ["Armee Mitte", "Armee Pommern"];
        assert!(matches!(
            renamed(&names, "Armee Mitte", "Armee Nord", json!({})),
            Outcome::Unchanged(_)
        ));
        assert!(matches!(
            renamed(&names, "Army 9", "Armee Nord", json!({})),
            Outcome::Diverged(_)
        ));
        assert!(verified(&renamed(
            &names,
            "Army 1",
            "Armee Mitte",
            json!({})
        )));
    }
}
