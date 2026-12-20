//! Pure settlement rules for unresolved Mac actions.
//!
//! Rule: compare only what the action can change. The game keeps running at
//! speed 3-5 while an action is journaled, so everything else drifts: other
//! research slots finish, other production lines gain efficiency, armies move
//! and lose strength, other queue lines progress, the date advances. A rule
//! that requires such state to stay equal returns `Unknown` forever, and an
//! unresolved `Dispatching` intent freezes all shared Mac input.
//!
//! Therefore each rule names the exact fields its action can write and
//! reads nothing else:
//! * `Reached` only when the exact target effect is present;
//! * `Unchanged` only when every effect the action could have is provably
//!   absent in those fields (drift in unrelated fields is ignored);
//! * `Diverged` when the compared fields show a settled outcome that is
//!   neither (recorded, never retried, does not freeze input);
//! * `Unknown` when a partial or foreign effect makes the fields ambiguous.
//!
//! Nothing here sends input, extends a deadline or replaces journal ownership.
use super::journal::Outcome;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    Reached,
    Unchanged,
    Diverged,
    Unknown,
}
impl Verdict {
    pub(super) fn outcome(self, detail: Value) -> Outcome {
        match self {
            Self::Reached => Outcome::Reached(detail),
            Self::Unchanged => Outcome::Unchanged(detail),
            Self::Diverged => Outcome::Diverged(detail),
            Self::Unknown => Outcome::Unknown,
        }
    }
}

/// A queue that should grow by `want` (training lines of one template,
/// construction of one building in one state). Lines of the same kind may
/// finish on their own, so a fall below `start` is ambiguous: recorded as
/// `Diverged`, never as `Reached` or `Unchanged`.
pub(super) fn queue_growth(start: i64, now: i64, want: i64) -> Verdict {
    if now >= start + want {
        Verdict::Reached
    } else if now == start {
        Verdict::Unchanged
    } else {
        Verdict::Diverged
    }
}

/// Training lines added by one call to new queues of its own: exactly `want` is Reached; more is
/// Diverged (the game queued divisions nobody asked for: S15-TRAINING read 9 for 7 as Verified
/// under `queue_growth`); none is Unchanged; fewer is Diverged.
pub(super) fn lines_added_exactly(added: i64, want: i64) -> Verdict {
    if added == want {
        Verdict::Reached
    } else if added == 0 {
        Verdict::Unchanged
    } else {
        Verdict::Diverged
    }
}

/// review 1210 S1-2: a command posted in process runs on the game's next frame. Until
/// `inproc::IPC_SETTLE` has passed since the post, an unchanged read proves nothing: it is re-read
/// (Unknown), never closed as not applied. Without a post (`posted` None) the outcome stands.
pub(super) fn after_post(posted: Option<std::time::Instant>, out: Outcome) -> Outcome {
    let early = posted.is_some_and(|t| t.elapsed() < super::inproc::IPC_SETTLE);
    match out {
        Outcome::Unchanged(_) if early => Outcome::Unknown,
        o => o,
    }
}

/// Battle-plan orders of one army. Only an order drawn by this action raises
/// the count; executing plans consume orders on their own, so a fall is
/// `Diverged` (the action may or may not have added one).
pub(super) fn order_growth(before: usize, now: usize) -> Verdict {
    if now > before {
        Verdict::Reached
    } else if now == before {
        Verdict::Unchanged
    } else {
        Verdict::Diverged
    }
}

/// Battle-plan orders by id (live F10): an id that was not there is a new order, even when it took the place of
/// another (a front replacing an area defence keeps the count); the same ids are unchanged; fewer is diverged.
pub(super) fn order_ids_growth(before: &[i32], now: &[i32]) -> Verdict {
    if now.iter().any(|id| !before.contains(id)) {
        Verdict::Reached
    } else if now.len() == before.len() {
        Verdict::Unchanged
    } else {
        Verdict::Diverged
    }
}

/// Training lines without a deployment location. Zero is the target.
pub(super) fn locations(start: usize, now: usize) -> Verdict {
    if now == 0 {
        Verdict::Reached
    } else if now < start {
        Verdict::Diverged
    } else {
        Verdict::Unchanged
    }
}

/// Own decision. `verified` is the dispatch's own proof (political power spent,
/// timer started or entry gone, observed in the same attempt). Political
/// power only rises on its own, so it cannot show "not taken" and is not
/// compared for Unchanged beyond the fall that proves a spend.
///
/// a fall of political power proves the take only when it is at least the decision's own script
/// cost (`cost_raw`, in the raw units political power is read in, less 1 % for rounding): any other spend in the
/// window (an advisor, a law, a second decision) would otherwise verify a decision the game never took. With the cost
/// unknown a fall alone is Unknown (read again; Unconfirmed at the window's end), never Reached.
pub(super) fn decision(
    verified: bool,
    timer: bool,
    pp_before: i64,
    pp_now: i64,
    cost_raw: Option<i64>,
) -> Verdict {
    let fall = pp_before - pp_now;
    if verified || timer {
        Verdict::Reached
    } else if fall > 0 {
        match cost_raw {
            Some(c) if c > 0 && fall * 100 >= c * 99 => Verdict::Reached,
            _ => Verdict::Unknown,
        }
    } else {
        Verdict::Unchanged
    }
}

/// National focus: only the focus slot and the completed set are compared.
/// A focus that completed inside the window was started by this action
/// (the pre-action check refused completed targets).
pub(super) fn focus(active: Option<&str>, key_completed: bool, key: &str) -> Verdict {
    match active {
        Some(a) if a == key => Verdict::Reached,
        Some(_) => Verdict::Unknown,
        None if key_completed => Verdict::Reached,
        None => Verdict::Unchanged,
    }
}

/// National focus posted through the in-process module: the game runs the command on its next frame, so while
/// `early` (inside the post's settle grace) an empty slot is not yet an answer and stays `Unknown`; after it the
/// plain focus rule decides. A focus started by the click path is read the same way with `early` false.
pub(super) fn focus_posted(
    active: Option<&str>,
    key_completed: bool,
    key: &str,
    early: bool,
) -> Verdict {
    match focus(active, key_completed, key) {
        Verdict::Unchanged if early => Verdict::Unknown,
        v => v,
    }
}

/// Army identities taken from a `hoi4_armies`-shaped view. Movement, strength,
/// states, commanders and plans are deliberately not captured: they drift.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Roster {
    names: BTreeSet<String>,
    /// Division id -> army name (None = unassigned).
    home: BTreeMap<String, Option<String>>,
    /// Army name -> army group name.
    parent: BTreeMap<String, Option<String>>,
    groups: BTreeSet<String>,
}
fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}
impl Roster {
    /// Army name -> its army group's name (None: in no group).
    pub(super) fn parents(&self) -> &BTreeMap<String, Option<String>> {
        &self.parent
    }
    /// The own army groups' names.
    pub(super) fn group_names(&self) -> &BTreeSet<String> {
        &self.groups
    }
    pub(super) fn from_view(view: &Value) -> Self {
        let mut out = Self::default();
        for army in view["armies"].as_array().into_iter().flatten() {
            let name = text(&army["army"]);
            for d in army["divisions"].as_array().into_iter().flatten() {
                out.home.insert(text(d), Some(name.clone()));
            }
            out.parent.insert(
                name.clone(),
                army["army_group"].as_str().map(str::to_string),
            );
            out.names.insert(name);
        }
        for d in view["unassigned"].as_array().into_iter().flatten() {
            out.home.insert(text(d), None);
        }
        for g in view["army_groups"].as_array().into_iter().flatten() {
            out.groups.insert(text(&g["army_group"]));
        }
        out
    }
    /// Compact durable form for a journal intent: army names and the pool's homes.
    pub(super) fn baseline(&self, pool: &[String]) -> Value {
        serde_json::json!({"names": self.names, "pool": pool})
    }
    /// Rebuild the part of a roster that `army_assign` compares: the army names and the
    /// pool divisions, which were unassigned when the intent was written.
    pub(super) fn from_baseline(v: &Value) -> (Self, Vec<String>) {
        let mut out = Self::default();
        for n in v["names"].as_array().into_iter().flatten() {
            out.names.insert(text(n));
        }
        let pool: Vec<String> = v["pool"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text)
            .collect();
        for d in &pool {
            out.home.insert(d.clone(), None);
        }
        (out, pool)
    }
    pub(super) fn new_names<'a>(&'a self, before: &'a Roster) -> Vec<&'a String> {
        self.names.difference(&before.names).collect()
    }
    /// A division known to both snapshots now belongs to another army.
    fn moved(&self, before: &Roster) -> bool {
        self.home
            .iter()
            .any(|(d, now)| before.home.get(d).is_some_and(|was| was != now))
    }
}

/// Army creation: a new army name appears. Unchanged only when no army was
/// added and no division known to both snapshots changed army. Divisions
/// destroyed, trained or moving do not matter.
pub(super) fn army_create(before: &Roster, now: &Roster) -> Verdict {
    if !now.new_names(before).is_empty() {
        Verdict::Reached
    } else if !now.moved(before) {
        Verdict::Unchanged
    } else {
        Verdict::Unknown
    }
}

/// A new army of this order's own divisions (`pool`: the unassigned ids that stood in the state). The verdict
/// reads only them: some of the pool in an army that was not there before and none of it in an army that was
/// is `Reached`; the pool still of no army (or gone) is `Unchanged`, whatever other army appeared meanwhile
/// (another order's new army in the same game hours is not this one's: the weakness `army_assign` had); a pool
/// division in a standing army is `Diverged` (the game put it elsewhere).
pub(super) fn army_create_own(before: &Roster, now: &Roster, pool: &[String]) -> Verdict {
    let (mut joined, mut elsewhere) = (0usize, 0usize);
    for d in pool
        .iter()
        .filter(|d| matches!(before.home.get(*d), Some(None)))
    {
        match now.home.get(d) {
            Some(Some(a)) if !before.names.contains(a) => joined += 1,
            Some(Some(_)) => elsewhere += 1,
            _ => {}
        }
    }
    if elsewhere > 0 {
        Verdict::Diverged
    } else if joined > 0 {
        Verdict::Reached
    } else {
        Verdict::Unchanged
    }
}

/// Adding unassigned divisions to the standing army `army` without a new army:
/// the only changes allowed among divisions known to both snapshots are
/// unassigned -> `army`, drawn from `pool` (the unassigned ids that stood in the
/// state). The verdict reads only what this order moves: the pool's divisions and
/// the target army. Some of the pool in `army` and none of it elsewhere is
/// `Reached`; the pool still of no army (or gone) is `Unchanged`; a pool division
/// in another army, or a division of another army now in `army`, is `Diverged`
/// (the game put them elsewhere); the target army gone with nothing moved is
/// `Unchanged`. Changes elsewhere in the roster (a new army, a detach or merge of
/// another order in the same game hours) never touch this order's verdict: a
/// deferred verdict is read hours after the post, while the other structure orders
/// of the war's opening run (recorded wars: the same assign Verified in one war,
/// closed never_ran in the next because another army was made in between).
pub(super) fn army_assign(
    before: &Roster,
    now: &Roster,
    army: &str,
    pool: &[String],
    take: usize,
) -> Verdict {
    // The right-click moves the whole box selection, i.e. every unassigned division of the
    // pool, not only `take` of them (seen live: 10 joined where 8 were planned);
    // the army cap is restored afterwards with hoi4_army_split.
    // A large state can need several folds: the box may hold only part of the pool when no
    // other army stands there (then only pool divisions can move). Any such fold is reached.
    let _ = take;
    let (mut joined, mut elsewhere) = (0usize, 0usize);
    for d in pool
        .iter()
        .filter(|d| matches!(before.home.get(*d), Some(None)))
    {
        match now.home.get(d) {
            Some(Some(a)) if a == army => joined += 1,
            Some(Some(_)) => elsewhere += 1,
            // still of no army, or no longer read (destroyed)
            _ => {}
        }
    }
    // a division that stood in another army before and now stands in the target (only a
    // full roster before knows these; the journal's baseline keeps the pool alone)
    let pulled = now.home.iter().any(|(d, to)| {
        to.as_deref() == Some(army)
            && before
                .home
                .get(d)
                .is_some_and(|was| was.is_some() && was.as_deref() != Some(army))
    });
    if elsewhere > 0 || pulled {
        Verdict::Diverged
    } else if joined > 0 && now.names.contains(army) {
        Verdict::Reached
    } else {
        Verdict::Unchanged
    }
}

/// Gathering every unassigned division into one army (`target`, or a new army when None):
/// reached when no division the roster held unassigned before is still unassigned and each of
/// them joined the same army (the named one), with no division of another army moved.
pub(super) fn army_gather(before: &Roster, now: &Roster, target: Option<&str>) -> Verdict {
    let pool: Vec<&String> = before
        .home
        .iter()
        .filter(|(_, a)| a.is_none())
        .map(|(d, _)| d)
        .collect();
    if pool.is_empty() {
        return Verdict::Unknown;
    }
    let others_moved = now
        .home
        .iter()
        .any(|(d, a)| before.home.get(d).is_some_and(|b| b.is_some() && b != a));
    let homes: BTreeSet<Option<&str>> = pool
        .iter()
        .map(|d| now.home.get(*d).and_then(|a| a.as_deref()))
        .collect();
    if homes.len() == 1 && homes.contains(&None) && !others_moved {
        return Verdict::Unchanged;
    }
    let one_home = homes.len() == 1 && !homes.contains(&None);
    let right_home = match target {
        Some(t) => homes.contains(&Some(t)),
        None => true,
    };
    if one_home && right_home && !others_moved {
        Verdict::Reached
    } else {
        Verdict::Unknown
    }
}

/// Merging army `source` into army `target`: every division the source held now belongs to
/// the target, and no other division changed army.
pub(super) fn army_merge(before: &Roster, now: &Roster, source: &str, target: &str) -> Verdict {
    let moving: Vec<&String> = before
        .home
        .iter()
        .filter(|(_, a)| a.as_deref() == Some(source))
        .map(|(d, _)| d)
        .collect();
    if moving.is_empty() {
        return Verdict::Unknown;
    }
    let arrived = moving
        .iter()
        .filter(|d| now.home.get(**d).and_then(|a| a.as_deref()) == Some(target))
        .count();
    let others_moved = now
        .home
        .iter()
        .any(|(d, a)| !moving.contains(&d) && before.home.get(d).is_some_and(|b| b != a));
    if arrived == 0 && !others_moved {
        Verdict::Unchanged
    } else if arrived == moving.len() && !others_moved {
        Verdict::Reached
    } else {
        Verdict::Unknown
    }
}
/// Splitting `count` divisions off `army`: one new army of exactly `count`
/// divisions, all taken from the source army.
pub(super) fn army_split(before: &Roster, now: &Roster, army: &str, count: usize) -> Verdict {
    let added = now.new_names(before);
    if added.is_empty() {
        return if now.moved(before) {
            Verdict::Unknown
        } else {
            Verdict::Unchanged
        };
    }
    if added.len() == 1 {
        let new = added[0];
        let taken: Vec<_> = now
            .home
            .iter()
            .filter(|(_, h)| h.as_deref() == Some(new.as_str()))
            .collect();
        let from_source = taken.iter().all(|(d, _)| {
            before
                .home
                .get(*d)
                .is_some_and(|h| h.as_deref() == Some(army))
        });
        if taken.len() == count && from_source {
            return Verdict::Reached;
        }
    }
    Verdict::Unknown
}

/// Army group creation over `armies`: all now share one group that did not
/// exist before. Unchanged only when none of them changed group.
pub(super) fn group_create(before: &Roster, now: &Roster, armies: &[String]) -> Verdict {
    let groups: Vec<_> = armies
        .iter()
        .map(|a| now.parent.get(a).cloned().flatten())
        .collect();
    if let Some(Some(g)) = groups.first() {
        if groups.iter().all(|x| x.as_ref() == Some(g)) && !before.groups.contains(g) {
            return Verdict::Reached;
        }
    }
    let unchanged = armies
        .iter()
        .all(|a| now.parent.get(a) == before.parent.get(a))
        && now.groups.is_subset(&before.groups);
    if unchanged {
        Verdict::Unchanged
    } else {
        Verdict::Unknown
    }
}

/// Armies into the existing army group `group`: every one of them now has it as parent.
/// Unchanged only when none of them changed group.
pub(super) fn group_join(before: &Roster, now: &Roster, armies: &[String], group: &str) -> Verdict {
    if armies
        .iter()
        .all(|a| now.parent.get(a).and_then(|p| p.as_deref()) == Some(group))
    {
        return Verdict::Reached;
    }
    if armies
        .iter()
        .all(|a| now.parent.get(a) == before.parent.get(a))
    {
        Verdict::Unchanged
    } else {
        Verdict::Unknown
    }
}

/// The two slots of one own research facility that `hoi4_special_project_assign`
/// can write: the assigned scientist (character id) and the running project
/// (template id). Everything else about the facility, the other facilities,
/// the scientists' experience and the breakthrough accounts drifts on its own
/// and is not compared. `now` is None when the facility is gone (captured or
/// dismantled), which proves nothing about this action.
pub(super) fn special_project(
    before: super::special_projects::Slots,
    now: Option<super::special_projects::Slots>,
    want_scientist: Option<u32>,
    want_project: Option<u32>,
) -> Verdict {
    let Some(now) = now else {
        return Verdict::Unknown;
    };
    let scientist_ok = want_scientist.is_none() || now.scientist == want_scientist;
    let project_ok = want_project.is_none() || now.project == want_project;
    if scientist_ok && project_ok {
        Verdict::Reached
    } else if now == before {
        // Neither slot this action writes changed: nothing happened.
        Verdict::Unchanged
    } else {
        // A settled partial or foreign outcome, e.g. the scientist went in but
        // the project did not start.
        Verdict::Diverged
    }
}
/// `hoi4_special_project_stop`: the facility's project (template id) before,
/// and now (project, whether its state machine is in the stopping state). A
/// project that simply vanished proves nothing about this click (it may have
/// completed), so only the stopping state is `Reached`.
pub(super) fn special_stop(before: Option<u32>, now: Option<(Option<u32>, bool)>) -> Verdict {
    match now {
        None | Some((None, _)) => Verdict::Unknown,
        Some((Some(p), true)) if Some(p) == before => Verdict::Reached,
        Some((Some(p), false)) if Some(p) == before => Verdict::Unchanged,
        Some(_) => Verdict::Diverged,
    }
}
/// `hoi4_special_project_unassign`: the facility's scientist slot only.
pub(super) fn special_unassign(
    before: Option<u32>,
    now: Option<super::special_projects::Slots>,
) -> Verdict {
    match now {
        None => Verdict::Unknown,
        Some(s) if s.scientist.is_none() => Verdict::Reached,
        Some(s) if s.scientist == before => Verdict::Unchanged,
        Some(_) => Verdict::Diverged,
    }
}
/// `hoi4_special_project_recruit`: the candidate is now an own scientist, is
/// still on offer (nothing happened), or vanished from both (unknown).
pub(super) fn special_recruit(owned_now: bool, offered_now: bool) -> Verdict {
    if owned_now {
        Verdict::Reached
    } else if offered_now {
        Verdict::Unchanged
    } else {
        Verdict::Unknown
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn c12_an_unchanged_read_right_after_an_in_process_post_is_not_yet_not_applied() {
        use serde_json::json;
        let now = std::time::Instant::now();
        assert!(matches!(
            after_post(Some(now), Outcome::Unchanged(json!({}))),
            Outcome::Unknown
        ));
        assert!(matches!(
            after_post(Some(now), Outcome::Reached(json!({}))),
            Outcome::Reached(_)
        ));
        assert!(matches!(
            after_post(None, Outcome::Unchanged(json!({}))),
            Outcome::Unchanged(_)
        ));
        let old = now - super::super::inproc::IPC_SETTLE - std::time::Duration::from_millis(5);
        assert!(matches!(
            after_post(Some(old), Outcome::Unchanged(json!({}))),
            Outcome::Unchanged(_)
        ));
    }

    #[test]
    fn a_front_that_takes_the_place_of_an_area_defence_is_a_new_order() {
        // live F10 (l1l2 Armee Nord -> 763: one area defence before, one order after)
        assert_eq!(
            super::order_ids_growth(&[40], &[52]),
            super::Verdict::Reached
        );
        assert_eq!(
            super::order_ids_growth(&[40], &[40, 52]),
            super::Verdict::Reached
        );
        assert_eq!(
            super::order_ids_growth(&[40], &[40]),
            super::Verdict::Unchanged
        );
        assert_eq!(
            super::order_ids_growth(&[40, 41], &[40]),
            super::Verdict::Diverged
        );
        assert_eq!(super::order_ids_growth(&[], &[]), super::Verdict::Unchanged);
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn special_stop_unassign_recruit_rules() {
        use super::super::special_projects::Slots;
        assert_eq!(
            special_stop(Some(7), Some((Some(7), true))),
            Verdict::Reached
        );
        assert_eq!(
            special_stop(Some(7), Some((Some(7), false))),
            Verdict::Unchanged
        );
        assert_eq!(special_stop(Some(7), Some((None, false))), Verdict::Unknown);
        assert_eq!(
            special_stop(Some(7), Some((Some(8), false))),
            Verdict::Diverged
        );
        assert_eq!(special_stop(Some(7), None), Verdict::Unknown);
        let held = Slots {
            scientist: Some(3),
            project: None,
        };
        let empty = Slots {
            scientist: None,
            project: None,
        };
        assert_eq!(special_unassign(Some(3), Some(empty)), Verdict::Reached);
        assert_eq!(special_unassign(Some(3), Some(held)), Verdict::Unchanged);
        assert_eq!(
            special_unassign(
                Some(3),
                Some(Slots {
                    scientist: Some(4),
                    project: None
                })
            ),
            Verdict::Diverged
        );
        assert_eq!(special_unassign(Some(3), None), Verdict::Unknown);
        assert_eq!(special_recruit(true, false), Verdict::Reached);
        assert_eq!(special_recruit(false, true), Verdict::Unchanged);
        assert_eq!(special_recruit(false, false), Verdict::Unknown);
    }

    #[test]
    fn special_project_slots_settle_on_what_the_action_writes() {
        use super::super::special_projects::Slots;
        let empty = Slots {
            scientist: None,
            project: None,
        };
        let crewed = Slots {
            scientist: Some(7),
            project: None,
        };
        let running = Slots {
            scientist: Some(7),
            project: Some(30),
        };
        assert_eq!(
            special_project(empty, Some(running), Some(7), Some(30)),
            Verdict::Reached
        );
        assert_eq!(
            special_project(empty, Some(crewed), Some(7), None),
            Verdict::Reached
        );
        assert_eq!(
            special_project(crewed, Some(running), None, Some(30)),
            Verdict::Reached
        );
        assert_eq!(
            special_project(empty, Some(empty), Some(7), Some(30)),
            Verdict::Unchanged
        );
        // scientist assigned, project not started: settled, neither reached nor unchanged
        assert_eq!(
            special_project(empty, Some(crewed), Some(7), Some(30)),
            Verdict::Diverged
        );
        // another scientist took the slot
        let other = Slots {
            scientist: Some(9),
            project: None,
        };
        assert_eq!(
            special_project(empty, Some(other), Some(7), None),
            Verdict::Diverged
        );
        // facility gone
        assert_eq!(
            special_project(empty, None, Some(7), None),
            Verdict::Unknown
        );
    }

    fn view(armies: &[(&str, &[&str], Option<&str>)], free: &[&str], groups: &[&str]) -> Roster {
        Roster::from_view(&json!({
            "armies": armies.iter().map(|(n, d, g)| json!({
                "army": n, "divisions": d, "army_group": g,
                "states": {"1": 3}, "main_state": 7, "plan_executing": true})).collect::<Vec<_>>(),
            "unassigned": free,
            "army_groups": groups.iter().map(|g| json!({"army_group": g})).collect::<Vec<_>>(),
        }))
    }

    #[test]
    fn queue_and_order_counts() {
        assert_eq!(queue_growth(2, 5, 3), Verdict::Reached);
        assert_eq!(queue_growth(2, 2, 3), Verdict::Unchanged);
        assert_eq!(queue_growth(2, 3, 3), Verdict::Diverged);
        assert_eq!(queue_growth(2, 1, 3), Verdict::Diverged);
        assert_eq!(lines_added_exactly(7, 7), Verdict::Reached);
        assert_eq!(lines_added_exactly(9, 7), Verdict::Diverged);
        assert_eq!(lines_added_exactly(0, 7), Verdict::Unchanged);
        assert_eq!(lines_added_exactly(5, 7), Verdict::Diverged);
        assert_eq!(order_growth(2, 3), Verdict::Reached);
        assert_eq!(order_growth(2, 2), Verdict::Unchanged);
        assert_eq!(order_growth(2, 1), Verdict::Diverged);
        assert_eq!(locations(3, 0), Verdict::Reached);
        assert_eq!(locations(3, 3), Verdict::Unchanged);
        assert_eq!(locations(3, 2), Verdict::Diverged);
        assert_eq!(locations(3, 4), Verdict::Unchanged);
    }

    #[test]
    fn a_create_is_judged_on_its_own_divisions_while_another_order_makes_an_army() {
        let before = view(&[("A", &["d1"], None)], &["u1", "u2", "w1"], &[]);
        let pool: Vec<String> = ["u1", "u2"].map(String::from).to_vec();
        // a concurrent create (another state's w1 into army W) while this order's pool still stands unassigned:
        // never this order's army (the old identity-only read said Reached)
        let other = view(
            &[("A", &["d1"], None), ("W", &["w1"], None)],
            &["u1", "u2"],
            &[],
        );
        assert_eq!(
            army_create(&before, &other),
            Verdict::Reached,
            "the weakness: any new army read as this one"
        );
        assert_eq!(army_create_own(&before, &other, &pool), Verdict::Unchanged);
        // both creates ran: this order's pool in its own new army
        let both = view(
            &[
                ("A", &["d1"], None),
                ("W", &["w1"], None),
                ("N", &["u1", "u2"], None),
            ],
            &[],
            &[],
        );
        assert_eq!(army_create_own(&before, &both, &pool), Verdict::Reached);
        // the pool went into a standing army: the game put it elsewhere
        let into_a = view(&[("A", &["d1", "u1"], None)], &["u2", "w1"], &[]);
        assert_eq!(army_create_own(&before, &into_a, &pool), Verdict::Diverged);
        // from the journal's baseline (a later look): names and pool only
        let (b, p) = Roster::from_baseline(&before.baseline(&pool));
        assert_eq!(army_create_own(&b, &other, &p), Verdict::Unchanged);
        assert_eq!(army_create_own(&b, &both, &p), Verdict::Reached);
    }

    #[test]
    fn assign_compares_only_the_moved_unassigned_divisions() {
        let before = view(
            &[("A", &["d1", "d2"], None), ("B", &["d3"], None)],
            &["u1", "u2", "u3"],
            &[],
        );
        let pool: Vec<String> = ["u1", "u2", "u3"].map(String::from).to_vec();
        // two of three absorbed (the army was nearly full); new divisions are ignored
        let now = view(
            &[("A", &["d1", "d2", "u1", "u2"], None), ("B", &["d3"], None)],
            &["u3", "n1"],
            &[],
        );
        assert_eq!(army_assign(&before, &now, "A", &pool, 2), Verdict::Reached);
        // a partial fold (a large state needing several boxes) is reached as well
        assert_eq!(army_assign(&before, &now, "A", &pool, 3), Verdict::Reached);
        let same = view(
            &[("A", &["d1", "d2"], None), ("B", &["d3"], None)],
            &["u1", "u2", "u3"],
            &[],
        );
        assert_eq!(
            army_assign(&before, &same, "A", &pool, 3),
            Verdict::Unchanged
        );
        // a division taken out of B, the pool in a new army or in another army is never
        // Reached: the game put them elsewhere (Diverged, a verdict, never "never ran")
        let stolen = view(
            &[("A", &["d1", "d2", "d3"], None), ("B", &[], None)],
            &["u1", "u2", "u3"],
            &[],
        );
        assert_eq!(
            army_assign(&before, &stolen, "A", &pool, 1),
            Verdict::Diverged
        );
        let fresh = view(
            &[
                ("A", &["d1", "d2"], None),
                ("B", &["d3"], None),
                ("C", &["u1"], None),
            ],
            &["u2", "u3"],
            &[],
        );
        assert_eq!(
            army_assign(&before, &fresh, "A", &pool, 1),
            Verdict::Diverged
        );
        let merged = view(
            &[("B", &["d1", "d2", "d3", "u1"], None)],
            &["u2", "u3"],
            &[],
        );
        assert_eq!(
            army_assign(&before, &merged, "A", &pool, 1),
            Verdict::Diverged
        );
        // the target gone with nothing of the pool moved: not applied
        let gone = view(&[("B", &["d3"], None)], &["u1", "u2", "u3"], &[]);
        assert_eq!(
            army_assign(&before, &gone, "A", &pool, 1),
            Verdict::Unchanged
        );
    }

    #[test]
    fn a_deferred_assign_is_judged_on_its_pool_while_other_structure_orders_run() {
        // the journal's baseline (names and pool only), read hours after the post: another
        // order made Army C from other divisions and moved d3 from B to C meanwhile
        let full = view(
            &[("A", &["d1", "d2"], None), ("B", &["d3"], None)],
            &["u1", "u2", "u3"],
            &[],
        );
        let pool: Vec<String> = ["u1", "u2", "u3"].map(String::from).to_vec();
        let (before, pool) = Roster::from_baseline(&{
            let mut b = full.baseline(&pool);
            b["army"] = serde_json::json!("A");
            b
        });
        let now = view(
            &[
                ("A", &["d1", "d2", "u1", "u2", "u3"], None),
                ("B", &[], None),
                ("C", &["d3", "n1"], None),
            ],
            &[],
            &[],
        );
        // was Unknown (a new army name anywhere), closed never_ran: one war's opening
        // Verified, the next one's never_ran, on the same order
        assert_eq!(army_assign(&before, &now, "A", &pool, 3), Verdict::Reached);
        let untouched = view(
            &[("A", &["d1", "d2"], None), ("C", &["d3"], None)],
            &["u1", "u2", "u3"],
            &[],
        );
        assert_eq!(
            army_assign(&before, &untouched, "A", &pool, 3),
            Verdict::Unchanged
        );
    }

    #[test]
    fn decision_political_power_income_is_drift() {
        // Income during the window raises PP; that alone is not "taken".
        assert_eq!(
            decision(false, false, 100, 160, Some(30)),
            Verdict::Unchanged
        );
        assert_eq!(decision(false, false, 100, 70, Some(30)), Verdict::Reached);
        assert_eq!(decision(false, true, 100, 160, None), Verdict::Reached);
        // Dispatch proved the take; later income must not turn it into NotApplied.
        assert_eq!(decision(true, false, 100, 160, None), Verdict::Reached);
        // C12: a smaller spend (an advisor of 10 hired in the window) is not this decision of 30
        assert_eq!(decision(false, false, 100, 90, Some(30)), Verdict::Unknown);
        // the cost unknown: a fall alone proves nothing
        assert_eq!(decision(false, false, 100, 70, None), Verdict::Unknown);
    }

    #[test]
    fn focus_compares_only_slot_and_completion() {
        assert_eq!(focus(Some("a"), false, "a"), Verdict::Reached);
        assert_eq!(focus(None, false, "a"), Verdict::Unchanged);
        assert_eq!(focus(None, true, "a"), Verdict::Reached);
        assert_eq!(focus(Some("b"), false, "a"), Verdict::Unknown);
    }

    #[test]
    fn a_focus_posted_in_process_waits_out_the_next_frame_before_not_applied() {
        // g129a: the slot read empty 3 ms after the post and the focus ran from that day
        assert_eq!(focus_posted(None, false, "a", true), Verdict::Unknown);
        assert_eq!(focus_posted(None, false, "a", false), Verdict::Unchanged);
        assert_eq!(focus_posted(Some("a"), false, "a", true), Verdict::Reached);
        assert_eq!(focus_posted(None, true, "a", true), Verdict::Reached);
        assert_eq!(focus_posted(Some("b"), false, "a", false), Verdict::Unknown);
    }

    #[test]
    fn create_ignores_movement_strength_and_new_divisions() {
        let before = view(&[("1st", &["d1", "d2"], None)], &["d3"], &[]);
        // Drift: d2 destroyed, d4 trained, army still the same.
        let drift = view(&[("1st", &["d1"], None)], &["d3", "d4"], &[]);
        assert_eq!(army_create(&before, &drift), Verdict::Unchanged);
        let made = view(
            &[("1st", &["d1", "d2"], None), ("2nd", &["d3"], None)],
            &[],
            &[],
        );
        assert_eq!(army_create(&before, &made), Verdict::Reached);
        // d3 joined the 1st army but no new army: foreign effect.
        let foreign = view(&[("1st", &["d1", "d2", "d3"], None)], &[], &[]);
        assert_eq!(army_create(&before, &foreign), Verdict::Unknown);
    }

    #[test]
    fn split_requires_exact_new_army_from_the_source() {
        let before = view(&[("1st", &["d1", "d2", "d3"], None)], &[], &[]);
        let drift = view(&[("1st", &["d1", "d2"], None)], &[], &[]);
        assert_eq!(army_split(&before, &drift, "1st", 1), Verdict::Unchanged);
        let done = view(
            &[("1st", &["d1", "d2"], None), ("2nd", &["d3"], None)],
            &[],
            &[],
        );
        assert_eq!(army_split(&before, &done, "1st", 1), Verdict::Reached);
        // Wrong size: partial.
        let partial = view(
            &[("1st", &["d1"], None), ("2nd", &["d2", "d3"], None)],
            &[],
            &[],
        );
        assert_eq!(army_split(&before, &partial, "1st", 1), Verdict::Unknown);
        // A new army made of foreign divisions.
        let other = view(
            &[("1st", &["d1", "d2", "d3"], None), ("2nd", &["d9"], None)],
            &[],
            &[],
        );
        assert_eq!(army_split(&before, &other, "1st", 1), Verdict::Unknown);
    }

    #[test]
    fn group_create_needs_one_new_shared_group() {
        let names = vec!["1st".to_string(), "2nd".to_string()];
        let before = view(&[("1st", &["d1"], None), ("2nd", &["d2"], None)], &[], &[]);
        let drift = view(&[("1st", &[], None), ("2nd", &["d2"], None)], &["d1"], &[]);
        assert_eq!(group_create(&before, &drift, &names), Verdict::Unchanged);
        let done = view(
            &[("1st", &["d1"], Some("AG")), ("2nd", &["d2"], Some("AG"))],
            &[],
            &["AG"],
        );
        assert_eq!(group_create(&before, &done, &names), Verdict::Reached);
        let half = view(
            &[("1st", &["d1"], Some("AG")), ("2nd", &["d2"], None)],
            &[],
            &["AG"],
        );
        assert_eq!(group_create(&before, &half, &names), Verdict::Unknown);
    }

    #[test]
    fn group_join_needs_every_army_under_the_named_group() {
        let names = vec!["1st".to_string(), "2nd".to_string()];
        let before = view(
            &[("1st", &["d1"], None), ("2nd", &["d2"], Some("B"))],
            &[],
            &["AG", "B"],
        );
        assert_eq!(
            group_join(&before, &before, &names, "AG"),
            Verdict::Unchanged
        );
        let done = view(
            &[("1st", &["d1"], Some("AG")), ("2nd", &["d2"], Some("AG"))],
            &[],
            &["AG", "B"],
        );
        assert_eq!(group_join(&before, &done, &names, "AG"), Verdict::Reached);
        let half = view(
            &[("1st", &["d1"], Some("AG")), ("2nd", &["d2"], Some("B"))],
            &[],
            &["AG", "B"],
        );
        assert_eq!(group_join(&before, &half, &names, "AG"), Verdict::Unknown);
    }
}
