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
use std::collections::BTreeMap;

/// How long an applied order stands before an order that undoes it may go (a game week).
pub const SETTLE_HOURS: GameHour = 7 * 24;

/// What the core remembers of the orders it sent (keyed by tool + objects).
#[derive(Default, Debug)]
pub struct Ledger {
    /// (tool, objects) -> (cause, hour, result) of the last order of that kind on those objects
    last: BTreeMap<String, (String, GameHour, Result_)>,
    /// objects -> (tool, hour) of the last applied order
    applied: BTreeMap<String, (String, GameHour)>,
}

fn kind_key(tool: &str, objects: &[String]) -> String {
    format!("{tool} {}", objects.join(","))
}

impl Ledger {
    /// Records an order's outcome (cause as sent).
    pub fn record(&mut self, order: &Order, out: &Outcome) {
        self.last.insert(
            kind_key(&order.tool, &order.objects),
            (order.cause.clone(), out.hour, out.result.clone()),
        );
        if out.result == Result_::Applied {
            for o in &order.objects {
                self.applied
                    .insert(o.clone(), (order.tool.clone(), out.hour));
            }
        }
    }
}

/// One invariant.
pub trait Rule {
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
}
