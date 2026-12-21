//! CHAIN CHECKS: properties of the units lane's decision chain that fail a replayed war without a
//! game. Each holds for any country and any war; none is relative to another build (that an older
//! build failed the same never makes a failure acceptable).
//!
//! 1. `attack_or_priced_reason`: at war with an enemy beaten down (its surrender progress above
//!    zero) or outnumbered on its border, no game day passes without an attack in progress (the
//!    lane's applied attack order standing, or the read's executing offensive) or a priced reason
//!    (a hold record carrying its value or its inputs).
//! 2. `order_answered`: every order the lane gives ends applied, or is answered within a game day
//!    by a different order on its object, the same order again when the refusal never reached
//!    the game, or a fault row naming its army or operation.
//! 3. `no_idle_division`: at war, no division stands in no front, offensive or plan of its army
//!    over a game day without a lane order tasking its army or a record naming why.
//! 4. `border_covered_or_named`: at war, every own border state the read names uncovered against
//!    a hostile neighbour is covered by a lane front order or its shortfall is named that day.
//! 5. `wait_has_end`: every wait or hold the lane records names when it ends.
//!
//! Open loop (see [`super::replay`]): the world does not react, so a check judges what the lane
//! decided against the recorded world, never what the decision would have done to it.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use super::core_draft::DAY;
use super::replay::{DayRow, Replay, Sent};

/// One failed property on one day.
#[derive(Clone, Debug, PartialEq)]
pub struct Violation {
    pub check: &'static str,
    pub date: String,
    pub detail: String,
}

pub const CHECKS: [&str; 5] = [
    "attack_or_priced_reason",
    "order_answered",
    "no_idle_division",
    "border_covered_or_named",
    "wait_has_end",
];

/// Every check over one replay and its days.
pub fn check_all(rp: &Replay, days: &[DayRow]) -> Vec<Violation> {
    let mut v = attack_or_priced_reason(days);
    v.extend(order_answered(rp, days));
    v.extend(no_idle_division(days));
    v.extend(border_covered_or_named(days));
    v.extend(wait_has_end(rp));
    v
}

fn stops(s: &Sent) -> bool {
    s.tool == "hoi4_army_fallback"
        || (s.tool == "hoi4_army_plan"
            && (s.args.get("clear_orders").is_some() || s.args.get("delete_order").is_some()))
}

/// A hold record that prices its reason: a value or its inputs (odds, force, planning).
pub fn priced(x: &Value) -> bool {
    let kind = x["kind"].as_str().unwrap_or("");
    let has = |k: &str| x.get(k).is_some_and(|v| !v.is_null());
    match kind {
        "war_held" => x["value"].is_number(),
        "operation_wait" => x["chosen"] == "wait" && has("inputs"),
        "operation_waiting" | "root_held" | "reserve" | "defence_answer" | "supply_stop_futile" => {
            has("value") || has("inputs") || has("odds")
        }
        _ => false,
    }
}

pub fn attack_or_priced_reason(days: &[DayRow]) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut attacking: BTreeSet<String> = BTreeSet::new();
    for r in days {
        for s in &r.orders {
            if s.verdict != "applied" {
                continue;
            }
            if s.attacks() {
                attacking.insert(s.army().unwrap_or("").to_string());
            } else if stops(s) {
                attacking.remove(s.army().unwrap_or(""));
            }
        }
        let beatable: Vec<String> = r
            .world
            .force
            .iter()
            .filter(|(t, (own, en, sur))| {
                r.world.at_war.contains(*t) && *own > 0.0 && (*sur > 0.0 || own >= en)
            })
            .map(|(t, (own, en, sur))| {
                format!("{t} (own {own} against {en} on the border, surrender {sur:.2})")
            })
            .collect();
        if beatable.is_empty()
            || !attacking.is_empty()
            || !r.world.attacking.is_empty()
            || r.holds.iter().any(priced)
        {
            continue;
        }
        out.push(Violation {
            check: "attack_or_priced_reason",
            date: r.date.clone(),
            detail: format!(
                "no attack in progress and no priced reason against {}",
                beatable.join(", ")
            ),
        });
    }
    out
}

pub fn order_answered(rp: &Replay, days: &[DayRow]) -> Vec<Violation> {
    let mut out = Vec::new();
    let last = rp
        .sent
        .iter()
        .map(|s| s.hour)
        .max()
        .unwrap_or(0)
        .max(days.last().map_or(0, |d| d.day * DAY + DAY - 1));
    let faults: Vec<&Value> = rp.records.iter().filter(|x| x["kind"] == "fault").collect();
    for (i, s) in rp.sent.iter().enumerate() {
        if s.verdict == "applied" || s.hour + DAY > last {
            continue;
        }
        let within = |h: i64| h > s.hour && h <= s.hour + DAY;
        let same_obj =
            |o: &Sent| o.object == s.object || (o.army().is_some() && o.army() == s.army());
        let code = s.verdict.trim_start_matches("gate:");
        let answered = rp.sent[i + 1..].iter().any(|o| {
            within(o.hour)
                && same_obj(o)
                && (o.tool != s.tool
                    || o.args != s.args
                    || o.verdict == "applied"
                    || crate::exec_rules::never_reached_game(code))
        }) || faults.iter().any(|f| {
            f["hour"]
                .as_i64()
                .is_some_and(|h| h >= s.hour && h <= s.hour + DAY)
                && (s.army().is_some_and(|a| f["army"] == a || f["group"] == a)
                    || f["code"].as_str() == Some(code))
        });
        if !answered {
            out.push(Violation {
                check: "order_answered",
                date: super::replay::date_of(s.hour),
                detail: format!(
                    "{} {} refused ({}) and not answered within a game day",
                    s.tool, s.args, s.verdict
                ),
            });
        }
    }
    out
}

pub fn no_idle_division(days: &[DayRow]) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut tasked: BTreeSet<String> = BTreeSet::new();
    let mut idle_since: BTreeMap<String, String> = BTreeMap::new();
    for r in days {
        for s in r.orders.iter().filter(|s| s.verdict == "applied") {
            if let Some(a) = s.army() {
                if stops(s) {
                    tasked.remove(a);
                } else if s.tool != "hoi4_army_detach" {
                    tasked.insert(a.to_string());
                }
            }
        }
        if r.world.at_war.is_empty() {
            idle_since.clear();
            continue;
        }
        let named: BTreeSet<&str> = r
            .holds
            .iter()
            .flat_map(|x| [x["army"].as_str(), x["group"].as_str()])
            .flatten()
            .collect();
        let ordered = |d: &str| {
            r.orders
                .iter()
                .any(|s| s.args.to_string().contains(&format!("\"{d}\"")))
        };
        let mut idle = Vec::new();
        for (d, army) in &r.world.untasked {
            let reason = (!army.is_empty()
                && (tasked.contains(army) || named.contains(army.as_str())))
                || ordered(d);
            if reason {
                idle_since.remove(d);
                continue;
            }
            match idle_since.get(d) {
                Some(since) if since != &r.date => idle.push(format!(
                    "{d} ({}) since {since}",
                    if army.is_empty() { "no army" } else { army }
                )),
                Some(_) => {}
                None => {
                    idle_since.insert(d.clone(), r.date.clone());
                }
            }
        }
        idle_since.retain(|d, _| r.world.untasked.contains_key(d));
        if !idle.is_empty() {
            out.push(Violation {
                check: "no_idle_division",
                date: r.date.clone(),
                detail: format!(
                    "{} divisions without a task over a game day and no reason: {}",
                    idle.len(),
                    idle.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
                ),
            });
        }
    }
    out
}

pub fn border_covered_or_named(days: &[DayRow]) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut fronted: BTreeSet<u64> = BTreeSet::new();
    for r in days {
        for s in r
            .orders
            .iter()
            .filter(|s| s.verdict == "applied" && s.tool == "hoi4_army_front")
        {
            fronted.extend(
                s.args["own_states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_u64()),
            );
        }
        if r.world.at_war.is_empty() {
            continue;
        }
        let named_state = |st: u64| {
            r.holds.iter().any(|x| {
                x["state"].as_u64() == Some(st)
                    || x["states"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|y| y.as_u64() == Some(st)))
            })
        };
        let named_tag = |t: &str| {
            r.holds.iter().any(|x| {
                (x.get("shortfall").is_some() || x.get("missing").is_some())
                    && (x["tag"] == t || x["against"] == t)
            })
        };
        let open: Vec<String> = r
            .world
            .empty_borders
            .iter()
            .filter(|(t, st)| !fronted.contains(st) && !named_state(*st) && !named_tag(t))
            .map(|(t, st)| format!("{t}:{st}"))
            .collect();
        if !open.is_empty() {
            out.push(Violation {
                check: "border_covered_or_named",
                date: r.date.clone(),
                detail: format!(
                    "{} hostile border states uncovered, no front order and no named shortfall: {}",
                    open.len(),
                    open.join(", ")
                ),
            });
        }
    }
    out
}

pub fn wait_has_end(rp: &Replay) -> Vec<Violation> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for x in &rp.records {
        let kind = x["kind"].as_str().unwrap_or("");
        let chosen = x["chosen"].as_str().unwrap_or("");
        let end = ["ends_when", "until", "ends", "back_when"]
            .iter()
            .any(|k| x[*k].as_str().is_some_and(|s| !s.is_empty()) || x[*k].is_number());
        let open = match kind {
            "operation_wait" => chosen == "wait" && !end,
            "war_held" => chosen == "held" && !x["cause"]["abort_line"].is_number() && !end,
            "root_held" | "operation_waiting" => !end && chosen != "free",
            _ => false,
        };
        let subject = format!(
            "{kind} {} {}",
            x["operation"].as_str().unwrap_or(""),
            x["rule"]
                .as_str()
                .or(x["root"].as_u64().map(|_| "root"))
                .unwrap_or(chosen)
        );
        if open && seen.insert(subject.clone()) {
            out.push(Violation {
                check: "wait_has_end",
                date: super::replay::date_of(x["hour"].as_i64().unwrap_or(0)),
                detail: format!(
                    "{subject}: no end named ({})",
                    x["reason"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(120)
                        .collect::<String>()
                ),
            });
        }
    }
    out
}

/// Violations counted by check (every check named, zero included).
pub fn tally(v: &[Violation]) -> BTreeMap<&'static str, usize> {
    let mut t: BTreeMap<&'static str, usize> = CHECKS.iter().map(|c| (*c, 0)).collect();
    for x in v {
        *t.entry(x.check).or_default() += 1;
    }
    t
}
