//! A units order posted in process (divisions into an army, a new army of them, a whole army into another) is
//! judged on a later look from the divisions' membership alone: the tool notes what it sent when it posts, and the
//! look reads only each division's army (the module's membership answer, else one memory walk) and the names of
//! the armies involved. The look never enters the tool: no baseline of its own, no input controller, no armies
//! body.
use super::journal::Outcome;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) const EXPECT_KIND: &str = "membership";

/// What a units order noted when it posted: `divisions` leave `army` (or, `loose`, stand outside any army) and all
/// join `into` (None: one new army).
pub(super) fn expect(army: &str, divisions: &[String], into: Option<&str>, loose: bool) -> Value {
    json!({"kind": EXPECT_KIND, "army": army, "divisions": divisions, "into": into, "loose": loose})
}

/// Pure. `now`: each division's army name (None: in no army, or gone); `sizes`: each army's division count now.
/// `any_final`: a look a whole game hour after the post (Unchanged and Diverged settle only then).
pub(super) fn judge(
    expect: &Value,
    now: &BTreeMap<String, Option<String>>,
    sizes: &BTreeMap<String, u64>,
    any_final: bool,
) -> Outcome {
    let army = expect["army"].as_str().unwrap_or("");
    let loose = expect["loose"].as_bool().unwrap_or(false);
    let into = expect["into"].as_str();
    let ids: Vec<String> = expect["divisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    if ids.is_empty() {
        return Outcome::Unknown;
    }
    let in_army: Vec<Option<String>> = ids.iter().map(|d| now.get(d).cloned().flatten()).collect();
    let source = (!loose).then(|| sizes.get(army).copied());
    let detail = super::detach_detail(army, &ids, &in_army, source);
    let all_out = in_army
        .iter()
        .all(|a| a.as_deref().is_some_and(|a| a != army && !a.is_empty()));
    let same = in_army.windows(2).all(|w| w[0] == w[1]);
    let target_ok = into.is_none_or(|t| in_army.first().and_then(|a| a.as_deref()) == Some(t));
    if all_out && same && target_ok {
        return Outcome::Reached(detail);
    }
    if !any_final {
        return Outcome::Unknown;
    }
    let unchanged = in_army.iter().all(|a| {
        if loose {
            a.is_none()
        } else {
            a.as_deref() == Some(army)
        }
    });
    if unchanged {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Diverged(detail)
    }
}

pub(super) const GROUP_KIND: &str = "army_group";

/// What an army-group order noted when it posted: `armies` all go under `group` (None: one new group, not one of
/// `before_groups`); `before` is each army's group then.
pub(super) fn expect_group(
    before: &super::settle::Roster,
    armies: &[String],
    group: Option<&str>,
) -> Value {
    let was: BTreeMap<&String, Option<&String>> = armies
        .iter()
        .map(|a| (a, before.parents().get(a).and_then(|p| p.as_ref())))
        .collect();
    json!({"kind": GROUP_KIND, "armies": armies, "group": group, "before": was,
        "before_groups": before.group_names()})
}

/// Pure: an army-group order's verdict from the armies' groups now (`parents`) and the own groups now.
pub(super) fn judge_group(
    expect: &Value,
    parents: &BTreeMap<String, Option<String>>,
    groups: &std::collections::BTreeSet<String>,
    any_final: bool,
) -> Outcome {
    let armies: Vec<&str> = expect["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if armies.is_empty() {
        return Outcome::Unknown;
    }
    let now: Vec<Option<&str>> = armies
        .iter()
        .map(|a| parents.get(*a).and_then(|p| p.as_deref()))
        .collect();
    let detail = json!({"armies": armies, "groups_now": now});
    let before_groups: Vec<&str> = expect["before_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let reached = match expect["group"].as_str() {
        Some(g) => now.iter().all(|p| *p == Some(g)),
        None => now
            .first()
            .copied()
            .flatten()
            .is_some_and(|g| now.iter().all(|p| *p == Some(g)) && !before_groups.contains(&g)),
    };
    if reached {
        return Outcome::Reached(detail);
    }
    if !any_final {
        return Outcome::Unknown;
    }
    let same = armies
        .iter()
        .zip(&now)
        .all(|(a, p)| expect["before"][*a].as_str() == *p);
    let no_new =
        expect["group"].is_string() || groups.iter().all(|g| before_groups.contains(&g.as_str()));
    if same && no_new {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Unknown
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_new_group_is_reached_from_the_noted_groups_not_from_the_look_s_own_baseline() {
        let before: BTreeMap<String, Option<String>> = [
            ("A".to_string(), None),
            ("B".to_string(), Some("G1".to_string())),
        ]
        .into_iter()
        .collect();
        let e = json!({"kind": GROUP_KIND, "armies": ["A", "B"], "group": null,
            "before": {"A": null, "B": "G1"}, "before_groups": ["G1"]});
        let groups = |v: &[&str]| {
            v.iter()
                .map(|s| s.to_string())
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert!(matches!(
            judge_group(&e, &before, &groups(&["G1"]), true),
            Outcome::Unchanged(_)
        ));
        assert!(matches!(
            judge_group(&e, &before, &groups(&["G1"]), false),
            Outcome::Unknown
        ));
        let now: BTreeMap<String, Option<String>> = [
            ("A".to_string(), Some("G2".to_string())),
            ("B".to_string(), Some("G2".to_string())),
        ]
        .into_iter()
        .collect();
        assert!(matches!(
            judge_group(&e, &now, &groups(&["G1", "G2"]), false),
            Outcome::Reached(_)
        ));
        let join = json!({"kind": GROUP_KIND, "armies": ["A"], "group": "G1", "before": {"A": null}, "before_groups": ["G1"]});
        let joined: BTreeMap<String, Option<String>> = [("A".to_string(), Some("G1".to_string()))]
            .into_iter()
            .collect();
        assert!(matches!(
            judge_group(&join, &joined, &groups(&["G1"]), false),
            Outcome::Reached(_)
        ));
    }

    use super::*;

    fn now(rows: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        rows.iter()
            .map(|(d, a)| (d.to_string(), a.map(str::to_string)))
            .collect()
    }
    fn sizes(rows: &[(&str, u64)]) -> BTreeMap<String, u64> {
        rows.iter().map(|(a, n)| (a.to_string(), *n)).collect()
    }

    #[test]
    fn divisions_in_the_named_army_are_reached_with_the_detach_detail() {
        let e = expect(
            "Army 20",
            &["d1".into(), "d2".into()],
            Some("Army 19"),
            false,
        );
        let n = now(&[
            ("d1", Some("Army 19")),
            ("d2", Some("Army 19")),
            ("d3", Some("Army 20")),
        ]);
        match judge(&e, &n, &sizes(&[("Army 19", 9), ("Army 20", 1)]), false) {
            Outcome::Reached(d) => {
                assert_eq!(d["joined"], "Army 19");
                assert_eq!(d["source_left"], 1);
                assert_eq!(d["source_gone"], false);
            }
            _ => panic!("not reached"),
        }
    }

    #[test]
    fn a_new_army_is_reached_when_all_stand_together_outside_the_source_and_a_gone_source_says_so()
    {
        let e = expect("Army 20", &["d1".into(), "d2".into()], None, false);
        let n = now(&[("d1", Some("Army 21")), ("d2", Some("Army 21"))]);
        match judge(&e, &n, &sizes(&[("Army 21", 2)]), false) {
            Outcome::Reached(d) => {
                assert_eq!(d["joined"], "Army 21");
                assert_eq!(d["source_gone"], true);
            }
            _ => panic!("not reached"),
        }
    }

    #[test]
    fn nothing_moved_is_unknown_early_and_unchanged_after_an_hour_split_is_diverged() {
        let e = expect(
            "Army 20",
            &["d1".into(), "d2".into()],
            Some("Army 19"),
            false,
        );
        let still = now(&[("d1", Some("Army 20")), ("d2", Some("Army 20"))]);
        let s = sizes(&[("Army 20", 2)]);
        assert!(matches!(judge(&e, &still, &s, false), Outcome::Unknown));
        assert!(matches!(judge(&e, &still, &s, true), Outcome::Unchanged(_)));
        let half = now(&[("d1", Some("Army 19")), ("d2", Some("Army 20"))]);
        assert!(matches!(judge(&e, &half, &s, false), Outcome::Unknown));
        assert!(matches!(judge(&e, &half, &s, true), Outcome::Diverged(_)));
    }

    #[test]
    fn loose_divisions_joining_an_army_have_no_source() {
        let e = expect("", &["d1".into()], Some("Army 19"), true);
        let out = judge(&e, &now(&[("d1", Some("Army 19"))]), &sizes(&[]), false);
        match out {
            Outcome::Reached(d) => assert!(d["source_left"].is_null()),
            _ => panic!("not reached"),
        }
        let still = now(&[("d1", None)]);
        assert!(matches!(
            judge(&e, &still, &sizes(&[]), true),
            Outcome::Unchanged(_)
        ));
    }
}
