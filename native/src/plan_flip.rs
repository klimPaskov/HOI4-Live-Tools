//! A6 (coordinator 4, 4 Dec 2026, review e232 OBVIOUS-MISTAKES): a setting flipped back and
//! forth for years with every order Verified. film179: Armee Süd's supply motorisation 1 <-> 2
//! nineteen times (plan_logistics hubs: the raise for low supply lifted the supply over the floor,
//! the next pass lowered it to the standing level, the supply fell again), the truck line 3 <-> 4
//! factories twenty-one times (plan_manage missing_line_step took a factory from the largest line,
//! the balance rule gave it back); bu193fd Armee West Nord 2 -> 1 -> 2 -> 1 within weeks.
//!
//! The guard, for every order that sets a value (the tools in [`setting`]): an order that would
//! return a setting to the value it held before our last change of it, within REVERSAL_DAYS game
//! days of that change, is held and logged, unless the caller's basis (the real state that
//! justifies the order, [`super::State::act_basis`]) differs from the basis recorded with the
//! change it would undo. A caller that names no basis is held for the whole window.

use super::{GameHour, DAY};
use serde_json::Value;
use std::collections::HashMap;

/// How long a change stands before the same setting may be turned back without a changed basis:
/// longer than every rule's own rest between two orders on one setting (the hubs rule 7 days,
/// the production rules 1-14), so a pair of rules undoing each other is caught on its first
/// round trip.
pub(super) const REVERSAL_DAYS: GameHour = 30;

/// The setting an order changes and the value it sets: (key, value), or None for an order that
/// sets no single value.
pub(super) fn setting(name: &str, args: &Value) -> Option<(String, String)> {
    let s = |v: &Value| v.as_str().map(str::to_string);
    match name {
        "hoi4_army_motorization" => Some((
            format!("motorization:{}", s(&args["army"])?),
            args["level"].to_string(),
        )),
        "hoi4_production_set" => Some((
            format!("factories:{}", s(&args["equipment"])?),
            args["factories"].as_i64()?.to_string(),
        )),
        _ => None,
    }
}

/// One change of a setting by the executor.
#[derive(Clone, Debug, PartialEq)]
struct Change {
    /// the value before (None: not known, the first order on this setting)
    from: Option<String>,
    to: String,
    at: GameHour,
    basis: Option<String>,
    tag: String,
}

/// What the guard keeps (this server life).
#[derive(Default)]
pub(super) struct Memory {
    last: HashMap<String, Change>,
    /// the change before `last` of each setting
    prev: HashMap<String, Change>,
    /// holds by setting key (the run result's count)
    pub(super) held: HashMap<String, u32>,
}

/// Why the order is held, or None. Held: it would undo our last change of the setting, that
/// change had itself undone the one before (the setting already went there and back: one
/// correction is a decision, the second round trip is two rules or one rule against its own
/// effect), within REVERSAL_DAYS of the last change, and its basis is the one that change was
/// made on (or it names none). The production balance corrects a line within a day (plan
/// sim: 'pk' 4 -> 5, the balance 5 -> 4), which stays free.
pub(super) fn held(
    memory: &Memory,
    name: &str,
    args: &Value,
    basis: Option<&str>,
    now: GameHour,
) -> Option<String> {
    let (key, value) = setting(name, args)?;
    let last = memory.last.get(&key)?;
    if now >= last.at + REVERSAL_DAYS * DAY {
        return None;
    }
    let round_trip = last.from.as_deref() == Some(value.as_str())
        && memory
            .prev
            .get(&key)
            .is_some_and(|prev| prev.to == value && prev.from.as_deref() == Some(last.to.as_str()));
    if !round_trip {
        return turned_back(&key, last, &value, basis, now);
    }
    if basis.is_some() && basis != last.basis.as_deref() {
        return None;
    }
    Some(format!(
        "reversal_held: {key} {} -> {value} would undo the change {} -> {} made {} days ago by '{}' ({}); \
         held until {REVERSAL_DAYS} days have passed or the state behind it changes",
        last.to,
        value,
        last.to,
        (now - last.at) / DAY,
        last.tag,
        last.basis.as_deref().unwrap_or("no basis named")
    ))
}

/// A factory count turned back toward a value it left: the line's last change went one way (more
/// or fewer factories) more than a day ago, within REVERSAL_DAYS, and this order goes the other way
/// on the same basis (or none). fx193b (4 Dec 2026, cut3): the rifle line went 16 -> 21 by the
/// balance's +1 steps over two months and back to 18 by its dated-row step 23 days after the
/// last +1; the tank line 24 -> 26 -> 23 -> 26. Every step was a new value, so the exact-return
/// check above never matched and '[reversal_held]' never fired. The balance's own correction
/// within a day stays free (plan sim).
fn turned_back(
    key: &str,
    last: &Change,
    value: &str,
    basis: Option<&str>,
    now: GameHour,
) -> Option<String> {
    if !key.starts_with("factories:") || now <= last.at + DAY {
        return None;
    }
    let (from, to, next) = (
        last.from.as_deref()?.parse::<i64>().ok()?,
        last.to.parse::<i64>().ok()?,
        value.parse::<i64>().ok()?,
    );
    if next == to || (to - from).signum() == (next - to).signum() {
        return None;
    }
    if basis.is_some() && basis != last.basis.as_deref() {
        return None;
    }
    Some(format!(
        "reversal_held: {key} {to} -> {next} turns back the change {from} -> {to} made {} days ago by '{}' ({}); \
         held until {REVERSAL_DAYS} days have passed or the state behind it changes",
        (now - last.at) / DAY,
        last.tag,
        last.basis.as_deref().unwrap_or("no basis named")
    ))
}

/// Records an order that was carried out. The value before is the value our previous order set
/// (orders by other hands are not seen).
pub(super) fn record(
    memory: &mut Memory,
    name: &str,
    args: &Value,
    basis: Option<&str>,
    tag: &str,
    now: GameHour,
) {
    let Some((key, value)) = setting(name, args) else {
        return;
    };
    let from = memory.last.get(&key).map(|c| c.to.clone());
    if from.as_deref() == Some(value.as_str()) {
        return;
    }
    if let Some(last) = memory.last.remove(&key) {
        memory.prev.insert(key.clone(), last);
    }
    memory.last.insert(
        key,
        Change {
            from,
            to: value,
            at: now,
            basis: basis.map(str::to_string),
            tag: tag.to_string(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T0: GameHour = 1_000_000;

    #[test]
    fn film179_truck_line_three_four_three_is_held_after_the_first_round() {
        // film179 1936.11 on: missing_line_step ('ml') took a factory from the truck line (4 -> 3),
        // the balance rule ('bl') gave it back (3 -> 4), twenty-one orders
        let mut m = Memory::default();
        let set = |f: i64| json!({"line": 4, "equipment": "motorized_equipment_1", "factories": f});
        record(&mut m, "hoi4_production_set", &set(4), None, "bl", T0);
        record(&mut m, "hoi4_production_set", &set(3), None, "ml", T0);
        // one correction is free (the balance's own same-day corrections, plan sim)
        assert!(held(&m, "hoi4_production_set", &set(4), None, T0 + DAY).is_none());
        record(&mut m, "hoi4_production_set", &set(4), None, "bl", T0 + DAY);
        // the setting went 4 -> 3 -> 4: taking the factory again is the second round trip
        let why = held(&m, "hoi4_production_set", &set(3), None, T0 + 3 * DAY).unwrap();
        assert!(
            why.contains("factories:motorized_equipment_1 4 -> 3"),
            "{why}"
        );
        assert!(why.contains("by 'bl'"), "{why}");
        // a change on in the same direction is no reversal
        assert!(held(&m, "hoi4_production_set", &set(5), None, T0 + 3 * DAY).is_none());
        // after the window the setting may be turned back
        assert!(held(
            &m,
            "hoi4_production_set",
            &set(3),
            None,
            T0 + DAY + REVERSAL_DAYS * DAY
        )
        .is_none());
    }

    #[test]
    fn fx193b_a_factory_count_turned_back_toward_a_value_it_left_is_held() {
        // fx193b: rifles +1 steps 16 -> 21 (last on 1938.12.26), then 21 -> 20 on 1939.01.18 for
        // another row: 23 days after the last raise, a turn back
        let mut m = Memory::default();
        let set = |f: i64| json!({"line": 0, "equipment": "infantry_equipment_1", "factories": f});
        for (i, f) in [16, 17, 18, 19, 20, 21].into_iter().enumerate() {
            record(
                &mut m,
                "hoi4_production_set",
                &set(f),
                None,
                "bl",
                T0 + i as i64 * 10 * DAY,
            );
        }
        let last = T0 + 50 * DAY;
        let why = held(&m, "hoi4_production_set", &set(20), None, last + 23 * DAY).unwrap();
        assert!(
            why.contains("factories:infantry_equipment_1 21 -> 20 turns back the change 20 -> 21"),
            "{why}"
        );
        assert!(held(&m, "hoi4_production_set", &set(18), None, last + 23 * DAY).is_some());
        // on: free; within a day: the balance's own correction, free; after the window: free
        assert!(held(&m, "hoi4_production_set", &set(22), None, last + 23 * DAY).is_none());
        assert!(held(&m, "hoi4_production_set", &set(20), None, last + DAY).is_none());
        assert!(held(
            &m,
            "hoi4_production_set",
            &set(20),
            None,
            last + REVERSAL_DAYS * DAY
        )
        .is_none());
        // motorisation levels are judged by the exact return only
        let mut m = Memory::default();
        let lvl = |l: u64| json!({"army": "A", "level": l});
        record(&mut m, "hoi4_army_motorization", &lvl(1), None, "lg", T0);
        record(
            &mut m,
            "hoi4_army_motorization",
            &lvl(3),
            None,
            "lg",
            T0 + DAY,
        );
        assert!(held(&m, "hoi4_army_motorization", &lvl(2), None, T0 + 5 * DAY).is_none());
    }

    #[test]
    fn motorization_back_and_forth_is_held_unless_the_army_stands_elsewhere() {
        // bu193fd: Armee West Nord 2 -> 1 -> 2 -> 1 within weeks
        let mut m = Memory::default();
        let lvl = |l: u64| json!({"army": "Armee West Nord", "level": l});
        let here = Some("states 42,978");
        record(&mut m, "hoi4_army_motorization", &lvl(1), here, "lg", T0);
        record(
            &mut m,
            "hoi4_army_motorization",
            &lvl(2),
            here,
            "lg",
            T0 + 7 * DAY,
        );
        record(
            &mut m,
            "hoi4_army_motorization",
            &lvl(1),
            here,
            "lg",
            T0 + 7 * DAY,
        );
        assert!(held(&m, "hoi4_army_motorization", &lvl(2), here, T0 + 14 * DAY).is_some());
        // the army moved: its new place justifies the order
        assert!(held(
            &m,
            "hoi4_army_motorization",
            &lvl(2),
            Some("states 50,55"),
            T0 + 14 * DAY
        )
        .is_none());
        // another army is another setting
        assert!(held(
            &m,
            "hoi4_army_motorization",
            &json!({"army": "Armee Süd", "level": 2}),
            here,
            T0 + 14 * DAY
        )
        .is_none());
        // tools that set no single value are never held
        assert!(setting("hoi4_army_move", &json!({"army": "A"})).is_none());
    }
}
