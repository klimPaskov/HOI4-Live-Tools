//! Owner tests: every owner with NO plan row for its pool, and with a plan row the game REFUSES
//! (the owner takes an enabling substitute, holds the refused option until its dependency
//! changes, and never offers an unchanged refusal again).

use super::*;
use serde_json::json;

/// A doctrines read in the shape of hoi4_doctrines{include_catalog}: one folder with a grand
/// doctrine and two empty tracks, one folder without a grand doctrine, one short of experience.
fn doctrines() -> Value {
    json!({"experience": {"army": {"value": 150.0}, "navy": {"value": 10.0}, "air": {"value": 120.0}},
        "folders": [
            {"folder": "land", "grand_doctrine": {"id": "g_land"}, "experience": 150.0, "tracks": [
                {"track": "t1", "subdoctrine": {"id": "held_one"}},
                {"track": "t2", "subdoctrine": null, "available_subdoctrines": [
                    {"id": "a", "estimated_cost_after_reduction": 100.0},
                    {"id": "b", "estimated_cost_after_reduction": 60.0},
                    {"id": "c", "xp_cost": 40.0, "already_chosen_elsewhere": true}]},
                {"track": "t3", "subdoctrine": null, "available_subdoctrines": [
                    {"id": "d", "estimated_cost_after_reduction": 80.0}]}]},
            {"folder": "air", "grand_doctrine": null, "experience": 120.0, "tracks": [],
             "available_grand_doctrines": [
                {"id": "ga", "estimated_cost_after_reduction": 100.0},
                {"id": "gb", "estimated_cost_after_reduction": 90.0}]},
            {"folder": "naval", "grand_doctrine": {"id": "g_nav"}, "experience": 10.0, "tracks": [
                {"track": "n1", "subdoctrine": null, "available_subdoctrines": [
                    {"id": "n", "estimated_cost_after_reduction": 50.0}]}]}]})
}

fn pic_of(read: Value) -> Picture {
    picture_with(1, &[(doctrines_read(), read)])
}

fn taken(v: &[SlotVerdict]) -> Vec<String> {
    v.iter()
        .filter_map(|sv| match &sv.verdict {
            Verdict::Take { choice, .. } => Some(choice.id.clone()),
            Verdict::Hold { .. } => None,
        })
        .collect()
}

fn doctrine_owner(held: &HashMap<String, u64>) -> Doctrines<'_> {
    Doctrines {
        held,
        reserve: BTreeMap::new(),
        rows: BTreeSet::new(),
        preferred: BTreeMap::new(),
    }
}

#[test]
fn doctrines_with_no_plan_row_fill_every_folder_with_the_cheapest_offer_it_pays_for() {
    let held = HashMap::new();
    let v = doctrine_owner(&held).verdicts(&pic_of(doctrines()), &json!({}));
    // land: b (60) before d (80) and a (100); c is taken elsewhere; air: gb (90); naval: 10 < 50
    assert_eq!(taken(&v), vec!["b", "gb"]);
    let naval = v.iter().find(|sv| sv.slot.contains("naval")).unwrap();
    assert!(
        matches!(&naval.verdict, Verdict::Hold { why } if why.contains("waits for experience"))
    );
    // every verdict writes one record naming the slot and why
    let rec = record("doctrines", 1, &v[0], "hoi4_doctrine_adopt", json!({}));
    assert_eq!(rec["kind"], "choose");
    assert_eq!(rec["chose"]["id"], "b");
    assert_eq!(rec["chose"]["objects"][0], "slot:doctrine:land:t2");
    assert!(rec["why"].as_str().unwrap().contains("no plan row"));
    let rec = record("doctrines", 1, naval, "hoi4_doctrine_adopt", json!({}));
    assert_eq!(rec["kind"], "hold");
    // the order is the adopt tool with the slot's track
    let o = doctrine_owner(&held).order(
        &Choice {
            id: "b".into(),
            cause: "x".into(),
            data: json!({"track": "t2", "slot": "slot:doctrine:land:t2"}),
        },
        &Picture::default(),
    );
    assert_eq!(o.args, json!({"doctrine": "b", "track": "t2"}));
}

#[test]
fn a_named_doctrine_comes_first_and_the_best_named_one_the_experience_pays_for_is_taken() {
    let held = HashMap::new();
    let mut owner = doctrine_owner(&held);
    owner
        .preferred
        .insert("land".into(), vec!["a".into(), "d".into()]);
    owner.reserve.insert("army".into(), 60.0);
    // a (100) > 150 - 60; d (80) pays: the named d, not the cheaper unnamed b
    let v = owner.verdicts(&pic_of(doctrines()), &json!({}));
    assert_eq!(taken(&v)[0], "d");
    // nothing named pays: the folder waits for the named one (never an unnamed one instead)
    owner.reserve.insert("army".into(), 100.0);
    let v = owner.verdicts(&pic_of(doctrines()), &json!({}));
    let land = v.iter().find(|sv| sv.slot.contains("land")).unwrap();
    assert!(
        matches!(&land.verdict, Verdict::Hold { why } if why.contains("a (the plan's preference"))
    );
}

#[test]
fn a_refused_doctrine_is_held_until_its_slot_changes_and_the_next_offer_is_taken_at_once() {
    let mut held = HashMap::new();
    let owner = doctrine_owner(&held);
    let pic = pic_of(doctrines());
    // the plan's (preferred) b is refused by the game
    let b = owner
        .options(&pic)
        .into_iter()
        .find(|c| c.id == "b")
        .unwrap();
    held.insert(held_key("doctrines", "b"), Doctrines::dependency(&b));
    let v = doctrine_owner(&held).verdicts(&pic, &json!({}));
    // the substitute: d (80), the next cheapest on an empty track
    assert_eq!(taken(&v), vec!["d", "gb"]);
    // unchanged: b is never offered again
    assert!(doctrine_owner(&held)
        .options(&pic)
        .iter()
        .all(|c| c.id != "b"));
    // the track's offers change (a new subdoctrine unlocked): b is offered again
    let mut read = doctrines();
    read["folders"][0]["tracks"][1]["available_subdoctrines"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "e", "estimated_cost_after_reduction": 300.0}));
    assert!(doctrine_owner(&held)
        .options(&pic_of(read))
        .iter()
        .any(|c| c.id == "b"));
}

// ------------------------------------------------------------------------------------------------

/// hoi4_focus_available rows in the tool's shape: certain, unknown, unavailable, bypass and a
/// row the game module answered.
fn focus_rows() -> Value {
    json!({"focuses": [
        {"focus": "f_long", "state": "available", "days": 70},
        {"focus": "f_short", "state": "available", "days": 35},
        {"focus": "f_unknown", "state": "unknown", "days": 7, "unknown": ["has_idea"]},
        {"focus": "f_no", "state": "unavailable", "days": 7, "why": ["prerequisite"]},
        {"focus": "f_bypass", "state": "available", "days": 7, "bypass": true},
        {"focus": "f_game_no", "state": "available", "days": 7, "game": {"can_start": false}},
        {"focus": "f_done", "state": "available", "days": 7}]})
}

fn focus_pic() -> Picture {
    picture_with(1, &[(focus_rows_key(), focus_rows())])
}

fn focus_take(sv: &Option<SlotVerdict>) -> Option<String> {
    match &sv.as_ref()?.verdict {
        Verdict::Take { choice, .. } => Some(choice.id.clone()),
        Verdict::Hold { .. } => None,
    }
}

#[test]
fn focus_with_no_plan_row_starts_the_shortest_focus_the_game_certainly_lets_start() {
    let held = HashMap::new();
    let completed: BTreeSet<String> = ["f_done".to_string()].into();
    let none = |_: &str, _: Option<f64>| None;
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: BTreeSet::new(),
        filler: &none,
    };
    let sv = owner.verdict(&focus_pic(), &json!({}));
    // certain before unknown, shorter first; never unavailable, bypass, refused by the game,
    // or completed
    assert_eq!(focus_take(&sv).as_deref(), Some("f_short"));
    let ids: Vec<String> = owner
        .options(&focus_pic())
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, vec!["f_long", "f_short", "f_unknown"]);
    let rec = record(
        "focus",
        1,
        sv.as_ref().unwrap(),
        "hoi4_focus_start",
        json!({}),
    );
    assert!(rec["why"].as_str().unwrap().contains("no plan row"));
}

#[test]
fn a_refused_plan_focus_is_held_until_a_focus_completes_and_a_substitute_starts_at_once() {
    let mut held = HashMap::new();
    let mut completed: BTreeSet<String> = ["f_done".to_string()].into();
    let none = |_: &str, _: Option<f64>| None;
    // the plan names f_long: it comes first (rank 3) though longer
    let rows: BTreeSet<String> = ["f_long".to_string()].into();
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: rows.clone(),
        filler: &none,
    };
    assert_eq!(
        focus_take(&owner.verdict(&focus_pic(), &json!({}))).as_deref(),
        Some("f_long")
    );
    // the game refuses f_long: held on the completed set
    held.insert(held_key("focus", "f_long"), Focus::dependency(&completed));
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: rows.clone(),
        filler: &none,
    };
    assert_eq!(
        focus_take(&owner.verdict(&focus_pic(), &json!({}))).as_deref(),
        Some("f_short")
    );
    assert!(owner.options(&focus_pic()).iter().all(|c| c.id != "f_long"));
    // a focus completes: the refusal's dependency changed, f_long is tried again
    completed.insert("f_short".into());
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows,
        filler: &none,
    };
    assert_eq!(
        focus_take(&owner.verdict(&focus_pic(), &json!({}))).as_deref(),
        Some("f_long")
    );
}

#[test]
fn a_focus_that_would_break_a_deadline_waits_and_the_slot_takes_one_that_fits() {
    let held = HashMap::new();
    let completed: BTreeSet<String> = ["f_done".to_string()].into();
    // a deadline chain leaves 40 days: a 70-day filler waits, 35 fits
    let slack = |key: &str, days: Option<f64>| -> Option<String> {
        (days.unwrap_or(0.0) > 40.0).then(|| format!("{key} would make the chain late"))
    };
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: ["f_long".to_string()].into(),
        filler: &slack,
    };
    let sv = owner.verdict(&focus_pic(), &json!({}));
    assert_eq!(focus_take(&sv).as_deref(), Some("f_short"));
    let why = &sv.unwrap().rejected;
    assert!(why
        .iter()
        .any(|(id, _, w)| id == "f_long" && w.contains("late")));
    // nothing fits: a hold with the reason, never an empty slot without one
    let tight = |_: &str, _: Option<f64>| Some("every chain is late".to_string());
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: BTreeSet::new(),
        filler: &tight,
    };
    let sv = owner.verdict(&focus_pic(), &json!({})).unwrap();
    assert!(matches!(&sv.verdict, Verdict::Hold { why } if why.contains("every chain is late")));
}

#[test]
fn the_plans_harmless_list_ranks_above_the_owners_own_value() {
    let held = HashMap::new();
    let completed = BTreeSet::new();
    let none = |_: &str, _: Option<f64>| None;
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: BTreeSet::new(),
        filler: &none,
    };
    let sv = owner.verdict(&focus_pic(), &json!({"focus_harmless": ["f_unknown"]}));
    assert_eq!(focus_take(&sv).as_deref(), Some("f_unknown"));
}

#[test]
fn a_focus_is_valued_by_what_it_unlocks_toward_the_targets_and_the_shortest_only_breaks_ties() {
    let held = HashMap::new();
    let completed: BTreeSet<String> = ["f_done".to_string()].into();
    let none = |_: &str, _: Option<f64>| None;
    let owner = Focus {
        held: &held,
        completed: &completed,
        rows: BTreeSet::new(),
        filler: &none,
    };
    // a war target due when f_war completes; the files say f_long serves f_war (two steps)
    let plan = json!({"_targets": [
        {"id": "t_war_land", "kind": "force.land", "weight": 0.3, "expect": "1939.7.13",
         "by_condition": "focus_completed:f_war"},
        {"id": "t_gate", "kind": "politics.war_support", "weight": 0.0,
         "by_condition": "focus_available:f_short"}]});
    assert_eq!(target_focuses(&plan, &completed), vec!["f_war"]);
    let now = crate::plan_predicate::date_hour("1939.1.1").unwrap();
    let pic = picture_with(
        now,
        &[
            (focus_rows_key(), focus_rows()),
            (
                focus_target_rows_key(),
                json!({"focuses": [
                {"focus": "f_war", "state": "unavailable", "chain": ["f_long", "f_war"],
                 "serving": ["f_war", "f_long"]}]}),
            ),
        ],
    );
    let sv = owner.verdict(&pic, &plan).unwrap();
    // f_long (70 days) unlocks toward the war: before the shorter f_short; a weight-0 gate
    // adds nothing
    assert_eq!(focus_take(&Some(sv.clone())).as_deref(), Some("f_long"));
    let rec = record("focus", now, &sv, "hoi4_focus_start", json!({}));
    assert!(
        rec["why"]
            .as_str()
            .unwrap()
            .contains("unlocks toward t_war_land"),
        "{rec}"
    );
    // with no target touching any offer: no valuation, the shortest certain one, said so
    let sv = owner.verdict(&pic, &json!({})).unwrap();
    assert_eq!(focus_take(&Some(sv.clone())).as_deref(), Some("f_short"));
    let rec = record("focus", now, &sv, "hoi4_focus_start", json!({}));
    assert!(
        rec["why"].as_str().unwrap().contains("no valuation"),
        "{rec}"
    );
}

#[test]
fn doctrine_experience_is_valued_by_the_targets_its_folder_serves() {
    let held = HashMap::new();
    let plan = json!({"_targets": [{"id": "t_air", "kind": "force.air", "weight": 0.2, "expect": "1940.1.1"}]});
    let v = doctrine_owner(&held).verdicts(&pic_of(doctrines()), &plan);
    let why = |slot: &str| match &v.iter().find(|sv| sv.slot.contains(slot)).unwrap().verdict {
        Verdict::Take { why, .. } | Verdict::Hold { why } => why.clone(),
    };
    assert!(why("air").contains("serves t_air"), "{}", why("air"));
    assert!(
        why("land").contains("no target this experience serves; no valuation: cheapest"),
        "{}",
        why("land")
    );
    assert_eq!(taken(&v), vec!["b", "gb"]);
}

#[test]
fn with_no_construction_row_the_queue_builds_what_the_nearest_target_calls_for() {
    let now = crate::plan_predicate::date_hour("1937.1.1").unwrap();
    let plan = |expect: &str| json!({"_targets": [{"id": "t_land", "kind": "force.land", "weight": 0.2, "expect": expect}]});
    // far away: civilian factories pay back first
    let (jobs, why) = construction_default(&plan("1939.1.1"), now, false);
    assert_eq!(jobs[0]["building"], "industrial_complex", "{why}");
    assert_eq!(jobs[0]["fallback_any_own_state"], true);
    // close: military factories
    let (jobs, why) = construction_default(&plan("1937.6.1"), now, false);
    assert_eq!(jobs[0]["building"], "arms_factory", "{why}");
    assert!(why.contains("t_land"));
    // no target: civilian; at war with civilians dropped: military
    assert_eq!(
        construction_default(&json!({}), now, false).0[0]["building"],
        "industrial_complex"
    );
    assert_eq!(
        construction_default(&json!({}), now, true).0[0]["building"],
        "arms_factory"
    );
}

#[test]
fn a_dated_naval_target_brings_dockyards_while_their_ships_can_still_arrive() {
    let now = crate::plan_predicate::date_hour("1937.1.1").unwrap();
    let plan = |navy: &str, w: f64| {
        json!({"_targets": [
        {"id": "t_sea", "kind": "force.navy", "weight": w, "expect": navy},
        {"id": "t_land", "kind": "force.land", "weight": 0.1, "expect": "1937.6.1"}]})
    };
    // the crossing is years away and weighs more: dockyards first, then military factories
    let (jobs, why) = construction_default(&plan("1939.6.1", 0.9), now, false);
    let b: Vec<&str> = jobs
        .iter()
        .map(|j| j["building"].as_str().unwrap())
        .collect();
    assert_eq!(b, vec!["dockyard", "arms_factory"], "{why}");
    assert!(why.contains("t_sea") && why.contains("not read"), "{why}");
    // a lighter crossing: dockyards after the factories
    let (jobs, _) = construction_default(&plan("1939.6.1", 0.01), now, false);
    assert_eq!(jobs.last().unwrap()["building"], "dockyard");
    // too close for a dockyard's ships to arrive: no dockyards
    let (jobs, why) = construction_default(&plan("1937.3.1", 0.9), now, false);
    assert!(jobs.iter().all(|j| j["building"] != "dockyard"), "{why}");
}

#[test]
fn doctrines_with_modifiers_are_valued_by_them_against_the_targets() {
    let held = HashMap::new();
    let mut read = doctrines();
    let t2 = &mut read["folders"][0]["tracks"][1]["available_subdoctrines"];
    // b is cheaper, a grants more (and a penalty that falls counts for it)
    t2[0]["modifiers"] =
        json!({"army_org_factor": 0.1, "category_infantry": 0.0, "category_infantry.attack": 0.1});
    t2[0]["reward_modifiers"] = json!({"land_reinforce_rate": 0.02, "attrition": -0.1});
    t2[1]["modifiers"] = json!({"army_org_factor": 0.05});
    read["folders"][0]["tracks"][2]["available_subdoctrines"][0]["modifiers"] = json!({});
    let plan = json!({"_targets": [{"id": "t_land", "kind": "force.land", "weight": 0.3, "expect": "1939.7.1"}]});
    let v = doctrine_owner(&held).verdicts(&pic_of(read.clone()), &plan);
    assert_eq!(taken(&v)[0], "a");
    let land = v.iter().find(|sv| sv.slot.contains("land")).unwrap();
    let Verdict::Take { why, .. } = &land.verdict else {
        panic!()
    };
    assert!(
        why.contains("serves t_land") && why.contains("valued by its modifiers"),
        "{why}"
    );
    // the plan's weights: only organisation counts (x3); a's 0.1 still beats b's 0.05
    let plan = json!({"_targets": plan["_targets"], "value": {"doctrine_weights": {"category_infantry": 0.0, "army_org_factor": 3.0, "land_reinforce_rate": 0.0, "attrition": 0.0}}});
    let v = doctrine_owner(&held).verdicts(&pic_of(read), &plan);
    assert_eq!(taken(&v)[0], "a");
    assert!(
        doctrine_strength(&json!({"modifiers": {"army_org_factor": 0.05}}), &plan).unwrap() > 0.14
    );
    assert_eq!(doctrine_strength(&json!({}), &plan), None);
}
