//! The order invariants (ARCHITECTURE-PLAN-1213 §3.3, draft 0): ONE rule file every order passes
//! before it leaves the executor core. A rejected order goes back to its lane as
//! `Refused(<rule name>: why)`. Rules here are general: no country, state or date.
//!
//! Draft 0 holds the rules that need only the core's own ledger and the picture:
//! - `stale_fact`: an order built on a section older than its `max_age` is not sent;
//! - `unchanged_cause`: an order refused (or still pending) is not sent again while its cause key
//!   is unchanged;
//! - `undo_pair`: no order that reverses one applied on the same objects inside the settle window.
//!
//! The declaration rule (every border with the enemy and its guarantors manned, the operation
//! drawn) and the attack rule (supply and odds) join as `Rule`s reading the same picture.

use crate::exec_core::{Order, Outcome, Picture, Result_};
use crate::plan_run::GameHour;
use serde_json::Value;
use std::collections::BTreeMap;

/// THE REFUSALS THAT MEAN THE ORDER NEVER REACHED THE GAME: the route refused before anything was
/// sent (the shared input or its lease busy, an open event or window, the target not in front,
/// the geometry unproven, a journal or plan lock). Such a refusal is no answer about the order:
/// no layer remembers it for its cause; the order goes again as soon as the route is free. (A live
/// bed: the war's group front refused input_busy once; the core's same-cause rule then held it
/// four months, no front was drawn, the declaration waited past its window.)
pub const NEVER_REACHED_GAME: &[&str] = &[
    "input_busy",
    "input_unavailable",
    "input_not_queued",
    "input_lease_required",
    "input_point_occluded",
    "input_target_not_frontmost",
    "input_geometry_unverified",
    "input_geometry_changed",
    "input_source_changed",
    "events_open",
    "event_open",
    "ui_blocked",
    "busy",
    "journal_busy",
    "plan_busy",
    "operative_busy",
];

/// THE ANSWERS THAT LEAVE IT UNKNOWN whether the order reached the game: the send may have started
/// (a call's timeout, no receipt, a read-back that failed after the input went, a run call that
/// ended with it in flight). Re-sent blind they make duplicates: the order counts as pending, and
/// goes again only when a read taken after the answer shows its effect absent (the lane's ledger:
/// `may_send_judged_by_world` / `judge_stale`); the core does not hold it for its cause either.
pub const UNKNOWN_IF_REACHED: &[&str] = &[
    "input_readback_failed",
    "timeout",
    "transport_timeout",
    "wall_timeout",
    "no_receipt",
    "no_result",
    "never_ran",
];

/// Detail after the code that proves the send never started (a `never_ran:` whose route was not up).
const NEVER_STARTED: &[&str] = &["inproc_route_unavailable"];

fn code_head(code: &str) -> (&str, &str) {
    let mut it = code.splitn(2, [':', ' ']);
    (it.next().unwrap_or(code), it.next().unwrap_or(""))
}

/// Whether a refusal code means the order never reached the game ([`NEVER_REACHED_GAME`]).
pub fn never_reached_game(code: &str) -> bool {
    let (head, detail) = code_head(code);
    NEVER_REACHED_GAME.contains(&head) || (head == "never_ran" && NEVER_STARTED.contains(&detail))
}

/// Whether an answer leaves it unknown that the order reached the game ([`UNKNOWN_IF_REACHED`]).
pub fn unknown_if_reached(code: &str) -> bool {
    !never_reached_game(code) && UNKNOWN_IF_REACHED.contains(&code_head(code).0)
}

/// How long an applied order stands before an order that undoes it may go (a game week).
pub const SETTLE_HOURS: GameHour = 7 * 24;

/// What the core remembers of the orders it sent (keyed by tool + objects).
#[derive(Default, Debug)]
pub struct Ledger {
    /// (tool, objects) -> (cause, hour, result) of the last order of that kind on those objects
    last: BTreeMap<String, (String, GameHour, Result_)>,
    /// objects -> (tool, hour) of the last applied order
    applied: BTreeMap<String, (String, GameHour)>,
    /// (tool, objects) -> (arguments, hour) of the last applied order of that kind: what stands in
    /// the game, read back ([`AlreadyStands`])
    stood: BTreeMap<String, (Value, GameHour)>,
}

fn kind_key(tool: &str, objects: &[String]) -> String {
    format!("{tool} {}", objects.join(","))
}

impl Ledger {
    /// Records an order's outcome (cause as sent).
    pub fn record(&mut self, order: &Order, out: &Outcome) {
        // a refusal from before the game (the route was not free) is no answer: nothing is
        // remembered for the cause, and an earlier answer of the game stands as it was
        if let Result_::Refused(code) | Result_::Diverged(code) = &out.result {
            if never_reached_game(code) || unknown_if_reached(code) {
                let k = kind_key(&order.tool, &order.objects);
                if self
                    .last
                    .get(&k)
                    .is_some_and(|(c, _, r)| *c == order.cause && *r == Result_::Pending)
                {
                    self.last.remove(&k);
                }
                return;
            }
        }
        self.last.insert(
            kind_key(&order.tool, &order.objects),
            (order.cause.clone(), out.hour, out.result.clone()),
        );
        if out.result == Result_::Applied {
            self.stood.insert(
                kind_key(&order.tool, &order.objects),
                (order.args.clone(), out.hour),
            );
            for o in &order.objects {
                self.applied
                    .insert(o.clone(), (order.tool.clone(), out.hour));
            }
        }
    }
}

impl Ledger {
    /// An order that left the core's hands without reaching the game (cut stale at its post,
    /// superseded, the run ended): its pending mark goes, so the same cause is never held by it.
    pub fn release(&mut self, order: &Order) {
        let k = kind_key(&order.tool, &order.objects);
        if self
            .last
            .get(&k)
            .is_some_and(|(c, _, r)| *c == order.cause && *r == Result_::Pending)
        {
            self.last.remove(&k);
        }
    }

    /// The hour an order equal to this one (tool, objects, arguments) was read back applied, while
    /// no other order was applied on any of its objects since.
    pub fn stands(&self, order: &Order) -> Option<GameHour> {
        let (args, hour) = self.stood.get(&kind_key(&order.tool, &order.objects))?;
        if *args != order.args {
            return None;
        }
        let untouched = order.objects.iter().all(|o| {
            self.applied
                .get(o)
                .is_none_or(|(t, h)| *t == order.tool && h == hour)
        });
        untouched.then_some(*hour)
    }
}

/// How long an applied order is taken to stand in the game when nothing else touched its objects:
/// a game day. A lane that sends it again inside it is refused (a live war bed: the same close air
/// support mission over the same state verified at five different hours).
pub const STANDS_HOURS: GameHour = 24;

/// An order equal to one read back applied within [`STANDS_HOURS`] (same tool, objects and
/// arguments, no other order applied on its objects since) is not sent again, unless the picture
/// shows its expected effect gone. Generic: no lane may flood the post with what already stands.
pub struct AlreadyStands;
impl Rule for AlreadyStands {
    fn name(&self) -> &'static str {
        "already_stands"
    }
    fn check(&self, order: &Order, pic: &Picture, ledger: &Ledger) -> Result<(), String> {
        let Some(hour) = ledger.stands(order) else {
            return Ok(());
        };
        if pic.hour - hour >= STANDS_HOURS {
            return Ok(());
        }
        if order.expect.as_ref().and_then(|e| e.holds(pic)) == Some(false) {
            return Ok(());
        }
        Err(format!(
            "the same {} on {} was read back applied at {hour}, nothing changed it since",
            order.tool,
            order.objects.join(",")
        ))
    }
}

/// One invariant.
pub trait Rule: Send {
    fn name(&self) -> &'static str;
    /// Err(why) refuses the order.
    fn check(&self, order: &Order, pic: &Picture, ledger: &Ledger) -> Result<(), String>;
    /// The enabling work a refusal names (X2 B1: "cover the border first"), which becomes an
    /// order of its own owner; None when waiting is the remedy.
    fn substitute(&self, _order: &Order, _pic: &Picture) -> Option<String> {
        None
    }
}

pub struct StaleFact;
impl Rule for StaleFact {
    fn name(&self) -> &'static str {
        "stale_fact"
    }
    fn check(&self, order: &Order, pic: &Picture, _: &Ledger) -> Result<(), String> {
        for f in &order.facts {
            match pic.age_hours(f) {
                None => return Err(format!("{f} is not in the picture")),
                Some(age) if age > order.max_age => {
                    return Err(format!("{f} is {age} h old (limit {} h)", order.max_age))
                }
                _ => {}
            }
            if pic.get(f).is_none() {
                return Err(format!("{f} could not be read"));
            }
        }
        Ok(())
    }
}

/// An order whose expected effect the picture already shows (the unit or line is already doing
/// it) is not sent (X2 4: drop an order equal to the current state).
pub struct AlreadySo;
impl Rule for AlreadySo {
    fn name(&self) -> &'static str {
        "already_so"
    }
    fn check(&self, order: &Order, pic: &Picture, _: &Ledger) -> Result<(), String> {
        match &order.expect {
            Some(e) if e.holds(pic) == Some(true) => {
                Err(format!("{} {} already shows it", e.section, e.path))
            }
            _ => Ok(()),
        }
    }
}

pub struct UnchangedCause;
impl Rule for UnchangedCause {
    fn name(&self) -> &'static str {
        "unchanged_cause"
    }
    fn check(&self, order: &Order, _: &Picture, ledger: &Ledger) -> Result<(), String> {
        match ledger.last.get(&kind_key(&order.tool, &order.objects)) {
            Some((cause, hour, Result_::Refused(code))) if *cause == order.cause => Err(format!(
                "refused {code} at {hour} for the same cause '{cause}'"
            )),
            Some((cause, hour, Result_::Pending)) if *cause == order.cause => {
                Err(format!("pending since {hour}"))
            }
            _ => Ok(()),
        }
    }
}

pub struct UndoPair;
impl Rule for UndoPair {
    fn name(&self) -> &'static str {
        "undo_pair"
    }
    fn check(&self, order: &Order, pic: &Picture, ledger: &Ledger) -> Result<(), String> {
        let Some(reverses) = &order.undoes else {
            return Ok(());
        };
        for o in &order.objects {
            if let Some((tool, hour)) = ledger.applied.get(o) {
                if tool == reverses && pic.hour - hour < SETTLE_HOURS {
                    return Err(format!(
                        "{o}: {tool} applied at {hour}, inside the settle window"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The rules in force, in order.
pub fn rules() -> Vec<Box<dyn Rule>> {
    vec![
        Box::new(StaleFact),
        Box::new(AlreadySo),
        Box::new(UnchangedCause),
        Box::new(AlreadyStands),
        Box::new(UndoPair),
    ]
}

/// Splits orders into those that pass every rule and those refused (with "rule: why").
pub fn check_all(
    orders: Vec<Order>,
    pic: &Picture,
    ledger: &Ledger,
    rules: &[Box<dyn Rule>],
) -> (Vec<Order>, Vec<(Order, String)>) {
    let mut ok = Vec::new();
    let mut refused = Vec::new();
    'next: for o in orders {
        for r in rules {
            if let Err(why) = r.check(&o, pic, ledger) {
                let then = r
                    .substitute(&o, pic)
                    .map(|s| format!("; first: {s}"))
                    .unwrap_or_default();
                refused.push((o, format!("{}: {why}{then}", r.name())));
                continue 'next;
            }
        }
        ok.push(o);
    }
    (ok, refused)
}

/// The pools a batch spends from, read from the picture: pool -> (section, JSON pointer). The game
/// checks every order of one batch against the pools as they stood BEFORE the batch, so two orders
/// that together overspend both pass its check; the core keeps the running budget instead.
pub const POOLS: &[(&str, &str, &str)] = &[
    ("political_power", "country", "/political_power"),
    ("command_power", "country", "/command_power"),
    ("experience:army", "country", "/experience/army"),
    ("experience:navy", "country", "/experience/navy"),
    ("experience:air", "country", "/experience/air"),
];

/// What a pool holds in the picture: a listed pool, or `equipment:<name>` from the stockpile.
pub fn pool_available(pic: &Picture, pool: &str) -> Option<f64> {
    if let Some(eq) = pool.strip_prefix("equipment:") {
        let body = pic.get("stockpile")?;
        return body["equipment"]
            .as_array()?
            .iter()
            .find(|r| r["equipment"].as_str() == Some(eq) || r["name"].as_str() == Some(eq))
            .and_then(|r| r["amount"].as_f64().or_else(|| r["stockpile"].as_f64()));
    }
    let (_, section, ptr) = POOLS.iter().find(|p| p.0 == pool)?;
    pic.get(section)?.pointer(ptr)?.as_f64()
}

/// Fits one batch to the pools BY VALUE: the orders that spend take from a running budget best
/// value per unit spent first (`Order.value` over the sum of its spends; equal values keep the
/// lanes' order), never first-come by lane registration; an order whose spend no longer fits is
/// held with the pool named, and "lost on value" with the order that took it when an order queued
/// after it took the pool on its better value. A pool the picture does not show lets one spender
/// through (the game's own check then holds for it) and holds the rest to the next hour, when the
/// picture shows what is left. The orders kept go out in the order given.
pub fn fit_batch(orders: Vec<Order>, pic: &Picture) -> (Vec<Order>, Vec<(Order, String)>) {
    let per_unit = |o: &Order| {
        let spent: f64 = o.spends.iter().map(|(_, a)| a.max(0.0)).sum();
        if spent > 0.0 {
            o.value / spent
        } else {
            f64::INFINITY
        }
    };
    let mut by_value: Vec<usize> = (0..orders.len()).collect();
    by_value.sort_by(|&x, &y| per_unit(&orders[y]).total_cmp(&per_unit(&orders[x])));
    let mut left: BTreeMap<String, Option<f64>> = BTreeMap::new();
    // per pool, the orders that took from it this batch (their place in the given order, id)
    let mut takers: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    let mut why_held: Vec<Option<String>> = vec![None; orders.len()];
    for &k in &by_value {
        let o = &orders[k];
        let mut over: Option<String> = None;
        for (pool, amount) in &o.spends {
            let have = *left
                .entry(pool.clone())
                .or_insert_with(|| pool_available(pic, pool));
            match have {
                Some(v) if v + 1e-9 < *amount => {
                    over = Some(format!(
                        "batch_budget: {pool} left {v:.1}, needs {amount:.1}"
                    ));
                }
                None if left.contains_key(&format!("spent:{pool}")) => {
                    over = Some(format!("batch_budget: {pool} unread; one spender an hour"));
                }
                _ => {}
            }
            if let Some(w) = over.as_mut() {
                if let Some((_, id)) = takers.get(pool).into_iter().flatten().find(|(i, _)| *i > k)
                {
                    w.push_str(&format!("; lost on value to {id}"));
                }
                break;
            }
        }
        if over.is_some() {
            why_held[k] = over;
            continue;
        }
        for (pool, amount) in &o.spends {
            if let Some(Some(v)) = left.get_mut(pool) {
                *v -= amount;
            } else {
                left.insert(format!("spent:{pool}"), None);
            }
            takers
                .entry(pool.clone())
                .or_default()
                .push((k, o.id.clone()));
        }
    }
    let mut keep = Vec::new();
    let mut held = Vec::new();
    for (o, why) in orders.into_iter().zip(why_held) {
        match why {
            Some(w) => held.push((o, w)),
            None => keep.push(o),
        }
    }
    (keep, held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_core::Section;
    use serde_json::json;
    use std::sync::Arc;

    fn pic(hour: GameHour, read_at: GameHour) -> Picture {
        let mut p = Picture {
            hour,
            ..Default::default()
        };
        p.sections.insert(
            "armies".into(),
            Section {
                counter: 1,
                body: Arc::new(json!({})),
                hour: read_at,
                error: None,
            },
        );
        p
    }

    /// A LIVE WAR BED'S AIR SEQUENCE: KG 3 'Blitz' close support over state 87 verified at 60791334,
    /// then sent again and verified at 60791343, 60791353, 60791359, 60791369 and 60791406: the
    /// copies inside the game day after are refused.
    #[test]
    fn an_order_read_back_applied_is_not_sent_again_while_it_stands() {
        let cas = |state: i64| {
            let mut o = Order::new(
                "air",
                "air:hoi4_air_mission:cas:87:KG_3__Blitz_",
                "hoi4_air_mission",
                json!({"wing": "KG 3 'Blitz'", "mission": "cas", "state_id": state}),
            );
            o.objects = vec!["wing:KG 3 'Blitz'".into()];
            o.cause = "air:hoi4_air_mission:cas:87:KG 3 'Blitz':Some(-87)".into();
            o
        };
        let mut l = Ledger::default();
        let applied = |o: &Order, hour| Outcome {
            id: o.id.clone(),
            lane: "air",
            tool: o.tool.clone(),
            hour,
            result: Result_::Applied,
        };
        l.record(&cas(87), &applied(&cas(87), 60791334));
        let rules: Vec<Box<dyn Rule>> = vec![Box::new(AlreadyStands)];
        for h in [60791343, 60791353, 60791357] {
            let (ok, no) = check_all(vec![cas(87)], &pic(h, h), &l, &rules);
            assert!(
                ok.is_empty() && no[0].1.starts_with("already_stands"),
                "{h}: {no:?}"
            );
        }
        // a day on, another state, or another order applied on the wing since: it goes
        assert_eq!(
            check_all(vec![cas(87)], &pic(60791334 + STANDS_HOURS, 0), &l, &rules)
                .0
                .len(),
            1
        );
        assert_eq!(
            check_all(vec![cas(98)], &pic(60791343, 0), &l, &rules)
                .0
                .len(),
            1
        );
        let mut rebase = Order::new(
            "air",
            "rb",
            "hoi4_air_rebase",
            json!({"wing": "KG 3 'Blitz'", "state_id": 63}),
        );
        rebase.objects = cas(87).objects;
        l.record(&rebase, &applied(&rebase, 60791350));
        assert_eq!(
            check_all(vec![cas(87)], &pic(60791353, 0), &l, &rules)
                .0
                .len(),
            1
        );
        // the stood order released when pending is not touched; a pending mark of the cause is
        let mut p = cas(98);
        p.id = "p".into();
        l.record(
            &p,
            &Outcome {
                id: "p".into(),
                lane: "air",
                tool: p.tool.clone(),
                hour: 60791360,
                result: Result_::Pending,
            },
        );
        assert!(UnchangedCause.check(&p, &pic(60791361, 0), &l).is_err());
        l.release(&p);
        assert!(UnchangedCause.check(&p, &pic(60791361, 0), &l).is_ok());
    }

    fn order(tool: &str, cause: &str) -> Order {
        let mut o = Order::new("t", "1", tool, json!({}));
        o.objects = vec!["army:A".into()];
        o.cause = cause.into();
        o.facts = vec!["armies".into()];
        o
    }

    fn out(hour: GameHour, r: Result_) -> Outcome {
        Outcome {
            id: "1".into(),
            lane: "t",
            tool: String::new(),
            hour,
            result: r,
        }
    }

    #[test]
    fn an_order_on_an_old_fact_is_not_sent() {
        let (ok, no) = check_all(
            vec![order("x", "c")],
            &pic(100, 50),
            &Ledger::default(),
            &rules(),
        );
        assert!(ok.is_empty());
        assert!(no[0].1.starts_with("stale_fact"), "{}", no[0].1);
        let (ok, _) = check_all(
            vec![order("x", "c")],
            &pic(100, 99),
            &Ledger::default(),
            &rules(),
        );
        assert_eq!(ok.len(), 1);
    }

    #[test]
    fn a_refused_order_goes_again_only_when_its_cause_changed() {
        let mut l = Ledger::default();
        l.record(
            &order("hoi4_railway_build", "gap:1"),
            &out(10, Result_::Refused("no_path".into())),
        );
        let p = pic(20, 20);
        let (ok, no) = check_all(vec![order("hoi4_railway_build", "gap:1")], &p, &l, &rules());
        assert!(ok.is_empty() && no[0].1.starts_with("unchanged_cause"));
        let (ok, _) = check_all(vec![order("hoi4_railway_build", "gap:2")], &p, &l, &rules());
        assert_eq!(ok.len(), 1);
    }

    #[test]
    fn an_order_the_picture_already_shows_is_dropped() {
        let mut o = order("hoi4_army_front", "c");
        o.expect = Some(crate::exec_core::Expect {
            section: "armies".into(),
            path: "".into(),
            test: crate::exec_core::ExpectTest::Equals(json!({})),
        });
        let (ok, no) = check_all(vec![o], &pic(5, 5), &Ledger::default(), &rules());
        assert!(ok.is_empty() && no[0].1.starts_with("already_so"), "{no:?}");
    }

    #[test]
    fn no_order_undoes_an_applied_one_inside_a_week() {
        let mut l = Ledger::default();
        l.record(
            &order("hoi4_army_merge", "fold"),
            &out(10, Result_::Applied),
        );
        let mut split = order("hoi4_army_split", "limit");
        split.undoes = Some("hoi4_army_merge".into());
        let (ok, no) = check_all(vec![split.clone()], &pic(20, 20), &l, &rules());
        assert!(ok.is_empty() && no[0].1.starts_with("undo_pair"));
        let (ok, _) = check_all(
            vec![split],
            &pic(10 + SETTLE_HOURS, 10 + SETTLE_HOURS),
            &l,
            &rules(),
        );
        assert_eq!(ok.len(), 1);
    }

    fn with_country(xp_army: f64) -> Picture {
        let mut p = Picture {
            hour: 50,
            ..Default::default()
        };
        p.sections.insert(
            "country".into(),
            crate::exec_core::Section {
                counter: 1,
                body: std::sync::Arc::new(json!({"experience": {"army": xp_army}})),
                hour: 50,
                error: None,
            },
        );
        p
    }

    #[test]
    fn two_template_edits_over_the_experience_budget_go_one_per_batch() {
        // the game checks both edits against the experience before the batch: both would pass,
        // the second then overspends; the core's running budget keeps the second back
        let edit = |id: &str, t: &str| {
            let mut o = Order::new("t", id, "hoi4_template_edit", json!({"template": t}));
            o.objects = vec![format!("template:{t}")];
            o.spends = vec![("experience:army".into(), 30.0)];
            o
        };
        let (ok, held) = fit_batch(
            vec![edit("a", "Inf"), edit("b", "Arm")],
            &with_country(50.0),
        );
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].id, "a");
        assert!(
            held[0]
                .1
                .starts_with("batch_budget: experience:army left 20.0"),
            "{}",
            held[0].1
        );
        // enough for both: both go
        let (ok, _) = fit_batch(
            vec![edit("a", "Inf"), edit("b", "Arm")],
            &with_country(60.0),
        );
        assert_eq!(ok.len(), 2);
        // a pool the picture does not show: one spender, the rest wait for the next picture
        let (ok, held) = fit_batch(
            vec![edit("a", "Inf"), edit("b", "Arm")],
            &Picture::default(),
        );
        assert_eq!((ok.len(), held.len()), (1, 1));
    }

    #[test]
    fn a_pool_goes_to_the_best_value_per_unit_not_the_first_lane() {
        // a lane registered first asks 30 for value 1, a later one 30 for value 9: the later wins
        let spend = |id: &str, value: f64, amount: f64| {
            let mut o = Order::new("t", id, "hoi4_template_edit", json!({"template": id}));
            o.value = value;
            o.spends = vec![("experience:army".into(), amount)];
            o
        };
        let (ok, held) = fit_batch(
            vec![spend("first", 1.0, 30.0), spend("better", 9.0, 30.0)],
            &with_country(50.0),
        );
        assert_eq!(
            ok.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            ["better"]
        );
        assert_eq!(held[0].0.id, "first");
        assert!(
            held[0]
                .1
                .starts_with("batch_budget: experience:army left 20.0")
                && held[0].1.ends_with("lost on value to better"),
            "{}",
            held[0].1
        );
        // by value PER UNIT: 6 for 10 (0.6 a unit) beats 9 for 30 (0.3 a unit); the rest fits too
        let (ok, held) = fit_batch(
            vec![
                spend("big", 9.0, 30.0),
                spend("small", 6.0, 10.0),
                spend("cheap", 0.1, 15.0),
            ],
            &with_country(50.0),
        );
        assert_eq!(
            ok.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            ["big", "small"],
            "kept in the given order"
        );
        assert_eq!(
            held.iter().map(|h| h.0.id.as_str()).collect::<Vec<_>>(),
            ["cheap"]
        );
        assert!(
            !held[0].1.contains("lost on value"),
            "nobody after it took it: {}",
            held[0].1
        );
    }

    #[test]
    fn one_task_force_named_in_two_new_fleets_goes_in_one() {
        // the game does not refuse the same object twice in one batch; the core does
        let fleet = |id: &str, v: f64| {
            let mut o = Order::new("t", id, "hoi4_fleet_new", json!({"task_forces": ["TF1"]}));
            o.objects = vec!["task_force:TF1".into()];
            o.value = v;
            o
        };
        let (sent, held) =
            crate::exec_core::resolve_objects(vec![fleet("f1", 1.0), fleet("f2", 2.0)]);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id, "f2");
        assert!(held[0].1.contains("task_force:TF1"), "{}", held[0].1);
    }
}
