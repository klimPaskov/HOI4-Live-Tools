//! Battles over time, for `hoi4_battles`: the recent organisation loss per hour of each side
//! (between two reads of the same battle) and the battles that ended between two reads, with
//! the side that lost them.
//!
//! The side damage counters of a land combat are CUMULATIVE since the battle began: on the
//! recorded day reads of a 1939 war (tests/replay/live-w18b, seven battles read on five game
//! days) every counter only grows with the battle's hours, and its growth between two reads
//! equals the organisation and strength the side's divisions lost in that interval. A per-hour
//! value is therefore the difference of two reads over the hours between them.
//!
//! An ended battle is judged by its last read: the side with fewer hours of organisation left at
//! its recent loss rate (organisation of the engaged divisions / organisation lost per hour) lost
//! it; a side with no engaged division left lost it. Battles that begin and end between two
//! reads are not seen. What a player sees: the battle list and the combat view.
use super::battles::{Battle, Side};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Ended battles kept for the tally (oldest dropped first).
const KEEP_ENDED: usize = 20_000;

/// Organisation lost per hour by each side (attacker, defender) between `prev` and `now`;
/// `None` for a side when the counter fell (a new battle under the same id) or no hour passed.
pub(super) fn recent_rates(prev: &Battle, now: &Battle) -> [Option<f64>; 2] {
    let hours = f64::from(now.hours - prev.hours);
    let rate = |k: usize| {
        let d = now.sides[k].org_taken - prev.sides[k].org_taken;
        (hours > 0.0 && d >= 0.0).then_some(d / hours)
    };
    [rate(0), rate(1)]
}

fn org_left(side: &Side) -> f64 {
    side.engaged.iter().map(|d| d.org).sum()
}

/// Hours until the side is broken at `rate` (None when it loses nothing).
fn hours_left(side: &Side, rate: Option<f64>) -> Option<f64> {
    let r = rate.filter(|r| *r > 0.0)?;
    Some(org_left(side) / r)
}

/// The loser of an ended battle by its last read: 0 attacker, 1 defender, None unknown.
pub(super) fn loser(last: &Battle, rates: [Option<f64>; 2]) -> Option<usize> {
    let empty = |k: usize| last.sides[k].engaged.is_empty();
    match (empty(0), empty(1)) {
        (true, false) => return Some(0),
        (false, true) => return Some(1),
        (true, true) => return None,
        _ => {}
    }
    let avg = |k: usize| (last.hours > 0).then(|| last.sides[k].org_taken / f64::from(last.hours));
    let h = |k: usize| hours_left(&last.sides[k], rates[k].or_else(|| avg(k)));
    match (h(0), h(1)) {
        (Some(a), Some(d)) if (a - d).abs() > f64::EPSILON => Some(if a < d { 0 } else { 1 }),
        (Some(_), None) => Some(0),
        (None, Some(_)) => Some(1),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ended {
    pub id: i32,
    pub province: i32,
    pub hours: i32,
    /// attacker and defender countries
    pub tags: [Vec<String>; 2],
    pub loser: Option<usize>,
    /// the read (game raw hour) that no longer showed it
    pub seen_gone_at: i32,
}

#[derive(Default)]
pub(super) struct Book {
    prev: BTreeMap<i32, (Battle, [Option<f64>; 2])>,
    ended: Vec<Ended>,
}

impl Book {
    /// One read of every battle in the world at game hour `date`: the recent rates of the battles
    /// read before, and the battles gone since the previous read added to the ended list.
    pub fn step(&mut self, now: &[Battle], date: i32) -> BTreeMap<i32, [Option<f64>; 2]> {
        let mut rates = BTreeMap::new();
        let mut next = BTreeMap::new();
        for b in now {
            let r = match self.prev.get(&b.id) {
                Some((p, _)) if b.hours > p.hours => recent_rates(p, b),
                Some((_, r_prev)) => *r_prev,
                None => [None, None],
            };
            rates.insert(b.id, r);
            next.insert(b.id, (b.clone(), r));
        }
        for (id, (last, r)) in std::mem::take(&mut self.prev) {
            if next.contains_key(&id) {
                continue;
            }
            let tags = [0, 1].map(|k| {
                let s = &last.sides[k];
                let mut t: Vec<String> = s
                    .engaged
                    .iter()
                    .chain(&s.reserve)
                    .map(|d| d.tag.clone())
                    .collect();
                t.sort();
                t.dedup();
                t
            });
            self.ended.push(Ended {
                id,
                province: last.province,
                hours: last.hours,
                tags,
                loser: loser(&last, r),
                seen_gone_at: date,
            });
        }
        if self.ended.len() > KEEP_ENDED {
            let cut = self.ended.len() - KEEP_ENDED;
            self.ended.drain(..cut);
        }
        self.prev = next;
        rates
    }

    /// The ended battles of `country`: won, lost, unknown in total and per enemy country, and the
    /// last few.
    pub fn summary(&self, country: &str) -> Value {
        let (mut won, mut lost, mut unknown) = (0, 0, 0);
        let mut by_enemy: BTreeMap<&str, [u32; 3]> = BTreeMap::new();
        let mut last = Vec::new();
        for e in &self.ended {
            let Some(ours) = (0..2).find(|&k| e.tags[k].iter().any(|t| t == country)) else {
                continue;
            };
            let slot = match e.loser {
                Some(l) if l == ours => {
                    lost += 1;
                    1
                }
                Some(_) => {
                    won += 1;
                    0
                }
                None => {
                    unknown += 1;
                    2
                }
            };
            for t in &e.tags[1 - ours] {
                by_enemy.entry(t.as_str()).or_default()[slot] += 1;
            }
            last.push(json!({"id": e.id, "province": e.province, "hours": e.hours,
                "role": if ours == 0 { "attacker" } else { "defender" },
                "enemies": e.tags[1 - ours],
                "result": match e.loser { Some(l) if l == ours => "lost", Some(_) => "won", None => "unknown" },
                "gone_at_raw_hour": e.seen_gone_at}));
        }
        let keep = last.len().saturating_sub(12);
        let by_enemy: serde_json::Map<String, Value> = by_enemy
            .into_iter()
            .map(|(t, [w, l, u])| (t.to_string(), json!({"won": w, "lost": l, "unknown": u})))
            .collect();
        json!({"country": country, "won": won, "lost": lost, "unknown": unknown,
            "by_enemy": by_enemy, "last": last.split_off(keep),
            "since": "the first hoi4_battles read of this server",
            "judged": "by the last read before the battle was gone: the side with fewer hours of organisation left at its recent loss rate lost it (no engaged division left: lost)",
            "not_seen": "battles that began and ended between two reads"})
    }
}

pub(super) static BOOK: std::sync::Mutex<Option<Book>> = std::sync::Mutex::new(None);

/// Track this read and put the recent rates into the answer's battles (by id) and the ended
/// battles of `country` under `ended`.
pub(super) fn annotate(out: &mut Value, all: &[Battle], date: i32, country: &str) {
    let Ok(mut guard) = BOOK.lock() else { return };
    let book = guard.get_or_insert_with(Book::default);
    let rates = book.step(all, date);
    let by_id: BTreeMap<i32, &Battle> = all.iter().map(|b| (b.id, b)).collect();
    if let Some(list) = out["list"].as_array_mut() {
        for b in list {
            let Some(id) = b["id"].as_i64().and_then(|i| i32::try_from(i).ok()) else {
                continue;
            };
            let (Some(r), Some(battle)) = (rates.get(&id), by_id.get(&id)) else {
                continue;
            };
            for (k, role) in ["attacker", "defender"].iter().enumerate() {
                let side = &mut b[*role];
                if !side.is_object() {
                    continue;
                }
                side["org_damage_per_hour_recent"] =
                    json!(r[k].map(|v| (v * 100.0).round() / 100.0));
                side["hours_until_broken_recent"] =
                    json!(hours_left(&battle.sides[k], r[k]).map(|h| (h * 10.0).round() / 10.0));
            }
        }
    }
    out["ended"] = book.summary(country);
}

#[cfg(test)]
mod tests {
    use super::super::battles::Division;
    use super::*;

    fn div(tag: &str, org: f64) -> Division {
        Division {
            id: format!("{tag}{org}"),
            tag: tag.into(),
            org,
            strength: 100.0,
            ..Default::default()
        }
    }
    fn battle(id: i32, hours: i32, att: (&str, f64, f64), def: (&str, f64, f64)) -> Battle {
        let side = |(t, org, taken): (&str, f64, f64)| Side {
            engaged: if org > 0.0 { vec![div(t, org)] } else { vec![] },
            org_taken: taken,
            ..Default::default()
        };
        Battle {
            id,
            province: 7,
            hours,
            sides: [side(att), side(def)],
            ..Default::default()
        }
    }

    #[test]
    fn recent_rate_is_the_counter_growth_per_hour() {
        let a = battle(1, 10, ("GER", 50.0, 4.0), ("POL", 40.0, 8.0));
        let b = battle(1, 20, ("GER", 45.0, 9.0), ("POL", 20.0, 28.0));
        assert_eq!(recent_rates(&a, &b), [Some(0.5), Some(2.0)]);
    }

    #[test]
    fn an_ended_battle_is_lost_by_the_side_closer_to_breaking() {
        let mut book = Book::default();
        book.step(
            &[battle(1, 10, ("GER", 50.0, 4.0), ("POL", 40.0, 8.0))],
            100,
        );
        book.step(
            &[battle(1, 20, ("GER", 45.0, 9.0), ("POL", 4.0, 28.0))],
            110,
        );
        book.step(&[], 120);
        let s = book.summary("GER");
        assert_eq!((s["won"].clone(), s["lost"].clone()), (json!(1), json!(0)));
        assert_eq!(s["by_enemy"]["POL"]["won"], json!(1));
        assert_eq!(book.summary("POL")["lost"], json!(1));
    }

    #[test]
    fn a_side_without_engaged_divisions_lost() {
        let last = battle(2, 5, ("GER", 0.0, 30.0), ("FRA", 60.0, 1.0));
        assert_eq!(loser(&last, [None, None]), Some(0));
    }
}
