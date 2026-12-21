//! Division moves through the in-process module (family `move`): the command a right click on a
//! province posts for each selected division (CMoveCommand), built by the game's own constructor and checked by the
//! game's own "can do" before it is posted (a refusal is deleted, never posted). hoi4_army_move keeps its name, schema
//! and Verified read-back (the divisions' headings); the mouse path stays the fallback in the same call. The family is
//! off under `HOI4_BACKEND=auto` until its live session (S20-MOVE) passes.
use super::inproc::{game_refused, Channel, Routed};
use super::inproc_units::request;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The module's per-request object limit (one command per division).
const MAX_OBJS: usize = 32;

/// The province a state order goes to by command, chosen as the mouse path aims: the state's port first (where a sea
/// transfer lands), else its largest victory point (the state's city), else its first province.
pub(super) fn state_target(
    provinces: &[i32],
    ports: &[i32],
    victory: &[(i32, f64)],
) -> Option<i32> {
    if let Some(p) = ports.iter().find(|p| provinces.contains(p)) {
        return Some(*p);
    }
    victory
        .iter()
        .filter(|(p, _)| provinces.contains(p))
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(p, _)| *p)
        .or_else(|| provinces.first().copied())
}

/// The divisions an order still has to reach, in the order given: neither marching on `to` (or on another of the
/// `wanted` provinces) nor standing in one of them (the target province, or every province of the target state).
pub(super) fn pending(
    ids: &[String],
    headings: &BTreeMap<String, i32>,
    at: &BTreeMap<String, Option<i32>>,
    to: i32,
    wanted: &[i32],
) -> Vec<String> {
    ids.iter()
        .filter(|d| {
            !headings
                .get(*d)
                .is_some_and(|h| *h == to || wanted.contains(h))
        })
        .filter(|d| {
            // standing there counts only while it is not marching away (live 115: a
            // division in the target province heading elsewhere was skipped)
            let marching_away = headings
                .get(*d)
                .is_some_and(|h| *h != 0 && *h != to && !wanted.contains(h));
            marching_away
                || !at
                    .get(*d)
                    .copied()
                    .flatten()
                    .is_some_and(|p| wanted.contains(&p))
        })
        .cloned()
        .collect()
}

/// Whether every posted division shows a new heading (non-zero and not the one it had before).
pub(super) fn all_started(
    before: &BTreeMap<String, i32>,
    now: &BTreeMap<String, i32>,
    ids: &[String],
) -> bool {
    !ids.is_empty()
        && ids.iter().all(|d| {
            now.get(d)
                .is_some_and(|h| *h != 0 && before.get(d) != Some(h))
        })
}

/// How long the read-back waits for the posted moves to show: the command runs on the game's next
/// frame, paused or not (live 115, s115a: a single read right after the post read NotApplied for
/// 9 of 12 in-process moves).
pub(super) const START_WAIT_MS: u64 = 1500;

/// Re-read the headings (`read`) until every posted division shows a new one, at most
/// START_WAIT_MS; true when they all did.
pub(super) fn wait_started(
    mut read: impl FnMut() -> crate::error::Result<BTreeMap<String, i32>>,
    before: &BTreeMap<String, i32>,
    ids: &[String],
) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(START_WAIT_MS);
    loop {
        if read().is_ok_and(|now| all_started(before, &now, ids)) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        crate::phase::sleep(std::time::Duration::from_millis(30));
    }
}

/// After the posts: in a batch with deferred verdicts (crate::image::VerdictMode::Defer) note what
/// was sent and return at once (the verdict comes from a newer image, `judge`); otherwise wait for
/// the headings as before (START_WAIT_MS).
pub(super) fn after_post(
    read: impl FnMut() -> crate::error::Result<BTreeMap<String, i32>>,
    before: &BTreeMap<String, i32>,
    ids: &[String],
    to: i32,
    wanted: &[i32],
) {
    if crate::image::verdict_mode() == crate::image::VerdictMode::Defer {
        let before: BTreeMap<&String, i32> = ids
            .iter()
            .map(|d| (d, before.get(d).copied().unwrap_or(0)))
            .collect();
        crate::image::note_expect(json!({"kind": EXPECT_KIND, "divisions": ids,
            "before": before, "to": to, "wanted": wanted}));
        return;
    }
    wait_started(read, before, ids);
}

/// The expectation a deferred move notes (see `judge`).
pub(super) const EXPECT_KIND: &str = "moves_started";

/// Whether a look at a deferred move may call it unchanged: only the last look (`Final`, two game hours after the post).
/// The game executing the command is not enough: the heading is set when its path search ends, later than the frame
/// that ran the command, so an executed move read unchanged at a `Judge` look is still unknown. Pure.
pub(super) fn settled_look(mode: crate::image::VerdictMode) -> bool {
    mode == crate::image::VerdictMode::Final
}

/// A deferred move judged on a newer image: every posted division has a new heading on the target
/// (or any new heading: a sea or long route heads for its first leg) or stands in a wanted province
/// -> reached; otherwise unknown until `settled_look` (a look at least one game hour after the post):
/// then none -> unchanged, some -> diverged. Pure.
pub(super) fn judge(
    expect: &Value,
    headings: &BTreeMap<String, i32>,
    at: &BTreeMap<String, Option<i32>>,
    settled_look: bool,
) -> super::journal::Outcome {
    use super::journal::Outcome;
    let ids: Vec<String> = expect["divisions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let wanted: Vec<i32> = expect["wanted"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_i64().map(|x| x as i32))
                .collect()
        })
        .unwrap_or_default();
    let before = |d: &str| expect["before"][d].as_i64().unwrap_or(0) as i32;
    let moved: Vec<&String> = ids
        .iter()
        .filter(|d| {
            let h = headings.get(*d).copied().unwrap_or(0);
            (h != 0 && h != before(d))
                || at
                    .get(*d)
                    .copied()
                    .flatten()
                    .is_some_and(|p| wanted.contains(&p))
        })
        .collect();
    let detail = json!({"divisions": ids.len(), "started_or_there": moved.len(),
        "not_started": ids.iter().filter(|d| !moved.contains(d)).collect::<Vec<_>>(), "judged": "newer_image"});
    if ids.is_empty() {
        return Outcome::Unobservable;
    }
    if moved.len() == ids.len() {
        Outcome::Reached(detail)
    } else if !settled_look {
        Outcome::Unknown
    } else if moved.is_empty() {
        Outcome::Unchanged(detail)
    } else {
        Outcome::Diverged(detail)
    }
}

/// The answer of the posts for one order: Done when any division's command was posted (the read-back judges the
/// whole order, and a mouse pass after it would order the posted divisions twice), Refused when the game's own check
/// refused every division and nothing was posted, Gui otherwise (nothing posted: the mouse path decides).
pub(super) fn routed(replies: Vec<Value>, what: &str) -> Routed {
    let posted: i64 = replies.iter().filter_map(|r| r["posted"].as_i64()).sum();
    if posted > 0 {
        return Routed::Done(json!({"backend":"inprocess","module":replies}));
    }
    if !replies.is_empty() && replies.iter().all(game_refused) {
        return Routed::Refused(what.to_string());
    }
    Routed::Gui
}

/// Each division ordered to the province, one command each, up to 32 divisions per request.
pub(super) fn move_divisions(ch: &mut Channel, divs: &[u64], province: i32) -> Routed {
    if divs.is_empty() || province < 1 {
        return Routed::Gui;
    }
    let mut replies = Vec::new();
    for part in divs.chunks(MAX_OBJS) {
        let posted_before = replies
            .iter()
            .any(|r: &Value| r["posted"].as_i64().unwrap_or(0) > 0);
        match request("move.division", part, &[], &[i64::from(province)], None)
            .and_then(|r| ch.post_raw(r))
        {
            Ok(reply) => replies.push(reply),
            // a later request failed after earlier divisions moved: the read-back judges the whole (never re-sent)
            Err(_) if posted_before => break,
            Err(_) => return Routed::Gui,
        }
    }
    routed(replies, "this move to this province")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// THE BENCH'S FALSE VERDICTS: a one-division move the module reported executed read its old heading at the
    /// look after execution and at the next picture (the path search had not ended), and closed NotApplied though
    /// the division moved (4-5 orders a run at speeds 3 and 4). Unchanged is said only at the last look.
    #[test]
    fn an_executed_move_read_unchanged_is_unknown_until_the_last_look() {
        use crate::image::VerdictMode;
        let expect =
            json!({"divisions": ["d1"], "before": {"d1": 6402}, "wanted": [3351], "to": 3351});
        let headings: BTreeMap<String, i32> = [("d1".to_string(), 6402)].into();
        let at: BTreeMap<String, Option<i32>> = [("d1".to_string(), Some(6000))].into();
        for mode in [VerdictMode::Early, VerdictMode::Judge] {
            assert!(matches!(
                judge(&expect, &headings, &at, settled_look(mode)),
                super::super::journal::Outcome::Unknown
            ));
        }
        assert!(matches!(
            judge(&expect, &headings, &at, settled_look(VerdictMode::Final)),
            super::super::journal::Outcome::Unchanged(_)
        ));
        let moved: BTreeMap<String, i32> = [("d1".to_string(), 3351)].into();
        assert!(matches!(
            judge(&expect, &moved, &at, settled_look(VerdictMode::Judge)),
            super::super::journal::Outcome::Reached(_)
        ));
    }

    #[test]
    fn a_move_request_names_the_divisions_and_one_province() {
        let r = request("move.division", &[0x10, 0x20], &[], &[1234], None).unwrap();
        assert_eq!(r["cmd"], "move.division");
        assert_eq!(r["objs"], "0x10,0x20");
        assert_eq!(r["vals"], "1234");
        assert!(r.get("divs").is_none() && r.get("obj2").is_none());
    }

    #[test]
    fn a_state_order_aims_at_the_port_then_the_largest_victory_point_then_the_first_province() {
        let provinces = [11, 12, 13];
        assert_eq!(state_target(&provinces, &[99, 13], &[(12, 5.0)]), Some(13));
        assert_eq!(
            state_target(&provinces, &[99], &[(12, 5.0), (11, 10.0), (77, 50.0)]),
            Some(11)
        );
        assert_eq!(
            state_target(&provinces, &[], &[(12, 3.0), (11, 3.0)]),
            Some(11)
        );
        assert_eq!(state_target(&provinces, &[], &[]), Some(11));
        assert_eq!(state_target(&[], &[1], &[(1, 1.0)]), None);
    }

    #[test]
    fn only_divisions_neither_marching_on_the_target_nor_standing_there_are_ordered() {
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let headings = BTreeMap::from([("a".to_string(), 7), ("b".to_string(), 3)]);
        let at = BTreeMap::from([
            ("a".to_string(), Some(1)),
            ("b".to_string(), Some(1)),
            ("c".to_string(), Some(8)),
            ("d".to_string(), None),
        ]);
        assert_eq!(pending(&ids, &headings, &at, 7, &[7, 8]), vec!["b", "d"]);
        // standing in the target while marching away: ordered again
        let away = BTreeMap::from([("c".to_string(), 99)]);
        let at_c = BTreeMap::from([("c".to_string(), Some(8))]);
        assert_eq!(
            pending(&["c".to_string()], &away, &at_c, 7, &[7, 8]),
            vec!["c"]
        );
        let still = BTreeMap::from([("c".to_string(), 0)]);
        assert!(pending(&["c".to_string()], &still, &at_c, 7, &[7, 8]).is_empty());
    }

    #[test]
    fn the_read_back_waits_until_every_posted_division_has_a_new_heading() {
        let before = BTreeMap::from([("a".to_string(), 0), ("b".to_string(), 5)]);
        let ids = vec!["a".to_string(), "b".to_string()];
        assert!(!all_started(&before, &before, &ids));
        let half = BTreeMap::from([("a".to_string(), 7), ("b".to_string(), 5)]);
        assert!(!all_started(&before, &half, &ids));
        let both = BTreeMap::from([("a".to_string(), 7), ("b".to_string(), 7)]);
        assert!(all_started(&before, &both, &ids));
        // the second read shows them: true without waiting the whole time
        let mut reads = vec![both.clone(), before.clone()];
        assert!(wait_started(
            || Ok(reads.pop().unwrap_or_default()),
            &before,
            &ids
        ));
        assert!(!all_started(&before, &both, &[]));
    }

    #[test]
    fn a_deferred_move_is_judged_on_a_newer_image() {
        use super::super::journal::Outcome;
        let e = json!({"kind": EXPECT_KIND, "divisions": ["a", "b"], "before": {"a": 0, "b": 5},
            "to": 7, "wanted": [7]});
        let none = BTreeMap::from([("a".to_string(), 0), ("b".to_string(), 5)]);
        let at: BTreeMap<String, Option<i32>> = BTreeMap::new();
        assert!(matches!(judge(&e, &none, &at, false), Outcome::Unknown));
        assert!(matches!(judge(&e, &none, &at, true), Outcome::Unchanged(_)));
        let half = BTreeMap::from([("a".to_string(), 7), ("b".to_string(), 5)]);
        assert!(matches!(judge(&e, &half, &at, false), Outcome::Unknown));
        assert!(matches!(judge(&e, &half, &at, true), Outcome::Diverged(_)));
        // b already stands in the target
        let at_b = BTreeMap::from([("b".to_string(), Some(7))]);
        assert!(matches!(
            judge(&e, &half, &at_b, false),
            Outcome::Reached(_)
        ));
        // a sea route: a new heading that is not the target counts as started
        let leg = BTreeMap::from([("a".to_string(), 99), ("b".to_string(), 98)]);
        assert!(matches!(judge(&e, &leg, &at, false), Outcome::Reached(_)));
    }

    #[test]
    fn any_posted_division_settles_in_process_and_a_full_game_refusal_is_the_answer() {
        let posted = json!({"ok":false,"posted":2,"objects":3,"per_object":[{"result":"posted"},{"result":"posted"},{"result":"refused_by_game_check"}]});
        assert!(matches!(routed(vec![posted], "x"), Routed::Done(_)));
        let refused = json!({"ok":false,"posted":0,"objects":2,"per_object":[{"result":"refused_by_game_check"},{"result":"refused_by_game_check"}]});
        assert!(matches!(
            routed(vec![refused.clone()], "x"),
            Routed::Refused(_)
        ));
        let module = json!({"ok":false,"posted":0,"objects":1,"per_object":[{"result":"not_own"}]});
        assert!(matches!(routed(vec![refused, module], "x"), Routed::Gui));
        let off = json!({"ok":false,"error":"family move off: posting off"});
        assert!(matches!(routed(vec![off], "x"), Routed::Gui));
        assert!(matches!(routed(vec![], "x"), Routed::Gui));
    }
}
