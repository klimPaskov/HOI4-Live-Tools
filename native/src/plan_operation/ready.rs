//! THE ATTACK READY (war engineer 146, 29 Nov 2026): an operation's attacker attacks with the
//! organisation and the planning the game says it can reach, and a front that loses its battles
//! worn out rests while another front carries the attack. Pure functions over the game's own
//! reads; the step that sends the stop and the execute is `ready_pace` in plan_operation.rs.
//!
//! The numbers are the game's (`hoi4_army_hq` defines, read from common/defines at call time):
//! PLAN_ATTACK_MIN_ORG_FACTOR_LOW / _MED / _HIGH are the organisation shares below which the
//! game's own plan does not attack with a division in careful / balanced / rush (0.85 / 0.70 /
//! 0.45 in 1.20.1.0); PLANNING_MAX is the planning cap before doctrines, the marshal and the
//! technology raise it; PLANNING_GAIN the planning a division builds a day. A division's own
//! maximum organisation is not stored by the game: the highest mean organisation the attacker's
//! divisions were read at (rested, before its battles) stands for it, and the highest planning
//! they were read at stands for the cap the doctrines and the commander give.
//!
//! Why: w129a (28 Nov 2026, the West) attacked France in the rush mode, where the game lets a
//! division attack down to 45% of its organisation: our attacking battles' organisation was
//! 26-36 against 60-69 in Belgium, planning 0.10-0.15 against 0.25-0.38, the game marked 4-7 of
//! every 6-11 of our attacks lost, and for 45 days France lost 0.49-0.57 men for each of ours.
use super::{list, text};
use serde_json::Value;
use std::collections::HashSet;

/// The game's defines the rule reads; None when any is missing (the rule then judges nothing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Defines {
    pub planning_max: f64,
    pub planning_gain: f64,
    /// organisation shares the game's plan attacks above: careful, balanced, rush
    pub org_careful: f64,
    pub org_balanced: f64,
    pub org_rush: f64,
}

impl Defines {
    /// From a `hoi4_army_hq` answer (`defines`).
    pub(super) fn of(read: &Value) -> Option<Defines> {
        let d = &read["defines"];
        let n = |k: &str| d[k].as_f64().filter(|v| v.is_finite() && *v > 0.0);
        Some(Defines {
            planning_max: n("PLANNING_MAX")?,
            planning_gain: n("PLANNING_GAIN")?,
            org_careful: n("PLAN_ATTACK_MIN_ORG_FACTOR_LOW")?,
            org_balanced: n("PLAN_ATTACK_MIN_ORG_FACTOR_MED")?,
            org_rush: n("PLAN_ATTACK_MIN_ORG_FACTOR_HIGH")?,
        })
    }
}

/// What one attacker reads now.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Reading {
    /// mean organisation of all its divisions
    pub org_mean: f64,
    /// mean organisation of the more worn half (the divisions in the battles)
    pub org_fighting: f64,
    /// division-weighted planning bonus (None: unread)
    pub planning: Option<f64>,
    /// its battles, and those the game marks lost (`pace::battle_odds`)
    pub battles: usize,
    pub lost: usize,
}

/// Organisation of the divisions of `members` from a hoi4_supply read: (mean, mean of the more
/// worn half); None when none reads one.
pub(super) fn organisation(supply: &Value, members: &HashSet<String>) -> Option<(f64, f64)> {
    let mut orgs: Vec<f64> = list(supply, "divisions")
        .iter()
        .filter(|d| members.contains(text(&d["army"])))
        .filter_map(|d| d["organisation"].as_f64())
        .collect();
    if orgs.is_empty() {
        return None;
    }
    orgs.sort_by(f64::total_cmp);
    let mean = orgs.iter().sum::<f64>() / orgs.len() as f64;
    let worn = &orgs[..orgs.len().div_ceil(2)];
    Some((mean, worn.iter().sum::<f64>() / worn.len() as f64))
}

/// Division-weighted planning bonus of `members` from a hoi4_armies roster; None when unread.
pub(super) fn planning(roster: &Value, members: &HashSet<String>) -> Option<f64> {
    let (mut sum, mut n) = (0.0, 0.0);
    for row in list(roster, "armies") {
        if !members.contains(text(&row["army"])) {
            continue;
        }
        let (Some(p), Some(d)) = (
            row["planning"]["mean"].as_f64(),
            row["division_count"].as_f64(),
        ) else {
            continue;
        };
        sum += p * d;
        n += d;
    }
    (n > 0.0).then(|| sum / n)
}

/// The planning cap the attacker can reach: the defines' cap, or the highest it was read at
/// (doctrines, the marshal and the technology raise it).
pub(super) fn planning_cap(defs: &Defines, peak: Option<f64>) -> f64 {
    peak.map_or(defs.planning_max, |p| p.max(defs.planning_max))
}

/// What the game's battle prediction and the attacker's organisation say about its attack.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Running {
    /// it attacks on
    Go,
    /// worn out and losing: it rests (the reason)
    Rest(String),
    /// worn out and losing, but no other front carries the attack and it can still attack in
    /// the rush mode: it goes on, and the notes say "attacking exhausted"
    Exhausted(String),
}

/// An executing attacker: does it rest? It rests when the game marks most of its battles lost
/// and its fighting divisions stand below the organisation the balanced mode attacks with
/// (`org_balanced` of its rested organisation), while another front carries the attack
/// (`others_carry`), or at once when they stand below even the rush mode's floor (the game's plan
/// would not attack with them in any mode). `peak` is its rested organisation.
pub(super) fn running(defs: &Defines, r: &Reading, peak: f64, others_carry: bool) -> Running {
    if peak <= 0.0 || r.battles == 0 || r.lost * 2 <= r.battles {
        return Running::Go;
    }
    let worn = r.org_fighting < defs.org_balanced * peak;
    if !worn {
        return Running::Go;
    }
    let spent = r.org_fighting < defs.org_rush * peak;
    let why = format!(
        "attacking exhausted: the fighting divisions at organisation {:.0} of {peak:.0} (the game's \
         balanced attack needs {:.0}, rush {:.0}), {} of {} battles marked lost by the game{}",
        r.org_fighting,
        defs.org_balanced * peak,
        defs.org_rush * peak,
        r.lost,
        r.battles,
        r.planning
            .map(|p| format!(", planning {p:.2}"))
            .unwrap_or_default()
    );
    if others_carry || spent {
        Running::Rest(why)
    } else {
        Running::Exhausted(format!(
            "{why}; no other front carries the attack: it goes on"
        ))
    }
}

/// Whether the attacker holds the organisation and the planning the game says it can reach:
/// its fighting divisions at the careful mode's share of its rested organisation, and planning
/// within a day's gain of its cap or no longer rising for a game day (`flat`: the cap where it
/// stands). Err(what is missing) otherwise; an unread figure holds nothing.
pub(super) fn ready(
    defs: &Defines,
    r: &Reading,
    peak: f64,
    cap: f64,
    flat: bool,
    org_flat: bool,
) -> Result<(), String> {
    let mut short = Vec::new();
    // organisation that stood a game day without rising holds nothing (`org_stalled`)
    if peak > 0.0 && r.org_fighting < defs.org_careful * peak && !org_flat {
        short.push(format!(
            "organisation {:.0} of the {:.0} the careful attack needs ({:.2} of {peak:.0})",
            r.org_fighting,
            defs.org_careful * peak,
            defs.org_careful
        ));
    }
    // planning at nothing: no order holds the army's planning, so waiting gains none (w150a,
    // 29 Nov 2026: 'Panzergruppe Ost waits to commence its attack for planning 0.00 of 0.30')
    if let Some(p) = r.planning.filter(|p| *p > 0.0) {
        if p + defs.planning_gain < cap && !flat {
            short.push(format!(
                "planning {p:.2} of {cap:.2} (+{:.2} a day)",
                defs.planning_gain
            ));
        }
    }
    if short.is_empty() {
        Ok(())
    } else {
        Err(short.join(", "))
    }
}

/// Whether a RESTING attacker may attack again (war engineer 151): its fighting divisions back at
/// the share of its rested organisation the game's balanced plan attacks with. The planning it
/// rebuilds while it rests is said, not waited for: from a stop it gains the game's daily rate
/// and its cap is weeks away. Err(what is missing) otherwise; an unread figure holds nothing.
/// p141b (29 Nov 2026): Panzergruppe Nord rested W+11.4 to W+24.3 for the careful share (37 of
/// 43) at about one organisation a day in winter, Panzergruppe Ost W+8.7 to W+15.8, while the
/// infantry took Warsaw; w150a: Panzergruppe Ost 'rests 4.3 days: organisation 21 of the 26 the
/// careful attack needs, planning 0.00 of 0.30'.
pub(super) fn rested(defs: &Defines, r: &Reading, peak: f64) -> Result<(), String> {
    if peak > 0.0 && r.org_fighting < defs.org_balanced * peak {
        return Err(format!(
            "organisation {:.0} of the {:.0} the balanced attack needs ({:.2} of {peak:.0}){}",
            r.org_fighting,
            defs.org_balanced * peak,
            defs.org_balanced,
            r.planning
                .map(|p| format!(", planning {p:.2}"))
                .unwrap_or_default()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn defs() -> Defines {
        Defines::of(
            &json!({"defines": {"PLANNING_MAX": 0.3, "PLANNING_GAIN": 0.02,
            "PLAN_ATTACK_MIN_ORG_FACTOR_LOW": 0.85, "PLAN_ATTACK_MIN_ORG_FACTOR_MED": 0.7,
            "PLAN_ATTACK_MIN_ORG_FACTOR_HIGH": 0.45}}),
        )
        .unwrap()
    }

    #[test]
    fn the_defines_come_from_the_game_or_nothing_is_judged() {
        assert_eq!(defs().org_balanced, 0.7);
        assert!(Defines::of(&json!({"defines": {"PLANNING_MAX": 0.3}})).is_none());
    }

    #[test]
    fn the_supply_and_the_roster_give_organisation_and_planning() {
        let supply = json!({"divisions": [
            {"army": "A", "organisation": 20.0}, {"army": "A", "organisation": 30.0},
            {"army": "A", "organisation": 70.0}, {"army": "A", "organisation": 80.0},
            {"army": "B", "organisation": 5.0}]});
        let a: HashSet<String> = HashSet::from(["A".to_string()]);
        assert_eq!(organisation(&supply, &a), Some((50.0, 25.0)));
        let roster = json!({"armies": [
            {"army": "A", "division_count": 30, "planning": {"mean": 0.1}},
            {"army": "C", "division_count": 10, "planning": {"mean": 0.3}}]});
        let ac: HashSet<String> = HashSet::from(["A".to_string(), "C".to_string()]);
        assert!((planning(&roster, &ac).unwrap() - 0.15).abs() < 1e-9);
        assert_eq!(planning_cap(&defs(), Some(0.38)), 0.38);
        assert_eq!(planning_cap(&defs(), None), 0.3);
    }

    #[test]
    fn a_worn_front_losing_its_battles_rests_while_another_carries_the_attack() {
        // w129a: France attacked at organisation 26-36 of about 70, 4-7 of 6-11 battles lost
        let r = Reading {
            org_mean: 45.0,
            org_fighting: 33.0,
            planning: Some(0.12),
            battles: 9,
            lost: 6,
        };
        assert!(matches!(running(&defs(), &r, 70.0, true), Running::Rest(_)));
        // nobody else carries it and it can still attack in rush: it goes on, named
        match running(&defs(), &r, 70.0, false) {
            Running::Exhausted(why) => assert!(why.contains("attacking exhausted"), "{why}"),
            other => panic!("{other:?}"),
        }
        // below the rush floor the game would not attack with them at all: it rests anyway
        let spent = Reading {
            org_fighting: 25.0,
            ..r.clone()
        };
        assert!(matches!(
            running(&defs(), &spent, 70.0, false),
            Running::Rest(_)
        ));
        // winning or fresh: it attacks on (Belgium: organisation 60-69, battles won)
        let winning = Reading {
            lost: 3,
            ..r.clone()
        };
        assert_eq!(running(&defs(), &winning, 70.0, true), Running::Go);
        let fresh = Reading {
            org_fighting: 62.0,
            ..r
        };
        assert_eq!(running(&defs(), &fresh, 70.0, true), Running::Go);
    }

    #[test]
    fn the_attack_commences_with_organisation_and_planning_near_the_reach() {
        let r = Reading {
            org_mean: 66.0,
            org_fighting: 62.0,
            planning: Some(0.37),
            battles: 0,
            lost: 0,
        };
        assert_eq!(ready(&defs(), &r, 70.0, 0.38, false, false), Ok(()));
        let worn = Reading {
            org_fighting: 50.0,
            ..r.clone()
        };
        assert!(ready(&defs(), &worn, 70.0, 0.38, false, false)
            .unwrap_err()
            .contains("organisation 50"));
        // organisation that stood a day without rising is not waited for (w169b)
        assert_eq!(ready(&defs(), &worn, 70.0, 0.38, false, true), Ok(()));
        let unplanned = Reading {
            planning: Some(0.12),
            ..r.clone()
        };
        assert!(ready(&defs(), &unplanned, 70.0, 0.38, false, false)
            .unwrap_err()
            .contains("planning 0.12 of 0.38"));
        // planning that stopped rising for a day stands at the cap where it is
        assert_eq!(ready(&defs(), &unplanned, 70.0, 0.38, true, false), Ok(()));
        // nothing read: nothing held
        let unread = Reading {
            planning: None,
            ..r
        };
        assert_eq!(ready(&defs(), &unread, 0.0, 0.38, false, false), Ok(()));
        // planning at nothing (no order holds it): not waited for
        let none = Reading {
            planning: Some(0.0),
            ..unread
        };
        assert_eq!(ready(&defs(), &none, 0.0, 0.38, false, false), Ok(()));
    }

    #[test]
    fn a_rest_ends_at_the_balanced_share_without_waiting_for_the_planning_cap() {
        // p141b: Panzergruppe Nord rested 13.5 days for the careful share (37 of 43)
        let r = Reading {
            org_mean: 32.0,
            org_fighting: 31.0,
            planning: Some(0.04),
            battles: 0,
            lost: 0,
        };
        assert_eq!(rested(&defs(), &r, 43.0), Ok(()));
        let worn = Reading {
            org_fighting: 25.0,
            ..r
        };
        let why = rested(&defs(), &worn, 43.0).unwrap_err();
        assert!(why.contains("organisation 25 of the 30"), "{why}");
        assert!(why.contains("planning 0.04"), "{why}");
    }
}
