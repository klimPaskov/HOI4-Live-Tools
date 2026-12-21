//! Division experience levels for `hoi4_armies` (the exercise lane judges "at max" from them): the level
//! thresholds (NDefines.NMilitary.UNIT_EXP_LEVELS) and the level exercises stop at (NMilitary.TRAINING_MAX_LEVEL)
//! read from the running install's defines (a later file wins, so a mod's values count), the level of a division
//! the way the game counts it (the number of thresholds at or below its experience), and the per-army summary.
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The game's level names in order (localisation UNIT_LEVEL_0..4); a mod with more thresholds gets `level_N`.
const NAMES: [&str; 5] = ["green", "trained", "regular", "seasoned", "veteran"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Levels {
    /// experience needed for level 1, 2, ... (ascending)
    pub thresholds: Vec<f64>,
    /// exercises raise a division to this level and no further
    pub training_max: usize,
    /// experience a division gains a day of exercise (NMilitary.UNIT_EXPERIENCE_PER_TRAINING_DAY; None: not in
    /// the defines read): the exercise lane weighs the days to the next level against the days to a war's lead
    pub per_day: Option<f64>,
}

impl Levels {
    pub fn level(&self, experience: f64) -> usize {
        self.thresholds
            .iter()
            .take_while(|t| experience >= **t)
            .count()
    }
    pub fn name(level: usize) -> String {
        NAMES
            .get(level)
            .map_or_else(|| format!("level_{level}"), |n| (*n).to_string())
    }
}

/// UNIT_EXP_LEVELS and TRAINING_MAX_LEVEL from the define texts in load order (pure). Both the table form
/// (`UNIT_EXP_LEVELS = { 0.1, ... },` inside NMilitary) and a mod's `NDefines.NMilitary.UNIT_EXP_LEVELS = {...}`
/// count; DEPLOY_TRAINING_MAX_LEVEL and the exile define are other names. None when either is missing.
pub(super) fn levels_from(texts: &[String]) -> Option<Levels> {
    let mut thresholds = None;
    for t in texts {
        for line in t.lines() {
            let code = line.split("--").next().unwrap_or_default();
            let Some(at) = whole_name(code, "UNIT_EXP_LEVELS") else {
                continue;
            };
            let rest = code[at + "UNIT_EXP_LEVELS".len()..].trim_start();
            let Some(rest) = rest.strip_prefix('=') else {
                continue;
            };
            let Some(inner) = rest
                .split_once('{')
                .and_then(|(_, r)| r.split_once('}'))
                .map(|(i, _)| i)
            else {
                continue;
            };
            let v: Option<Vec<f64>> = inner
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.parse().ok())
                .collect();
            if let Some(v) = v.filter(|v| !v.is_empty()) {
                thresholds = Some(v);
            }
        }
    }
    let training_max = super::landspec::define(texts, "TRAINING_MAX_LEVEL")?;
    if training_max < 0.0 || training_max.fract() != 0.0 {
        return None;
    }
    let per_day =
        super::landspec::define(texts, "UNIT_EXPERIENCE_PER_TRAINING_DAY").filter(|v| *v > 0.0);
    Some(Levels {
        thresholds: thresholds?,
        training_max: training_max as usize,
        per_day,
    })
}

fn whole_name(code: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = code[from..].find(name) {
        let at = from + i;
        let before = code[..at].chars().next_back();
        if !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some(at);
        }
        from = at + name.len();
    }
    None
}

/// The running install's levels; None when the install or a define is not found.
pub(super) fn levels(dir: &std::path::Path) -> Option<Levels> {
    levels_from(&super::volunteers::define_texts(dir))
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// One division's row: experience (0..1, three decimals) and its level name.
pub(super) fn division_json(experience: f64, levels: &Levels) -> Value {
    json!({"experience": round3(experience), "level": Levels::name(levels.level(experience))})
}

/// One army's summary (pure): divisions per level (every level named, zeros kept so a reader sees the scale),
/// the lowest and mean experience, whether it is exercising (the game's own flag, as read for the army), and
/// whether every division stands at or above the game's TRAINING_MAX_LEVEL (`at_training_max`: an exercise
/// gains nothing more; false while any division is below it or unread). `unread` counts divisions without a value.
pub(super) fn army_summary(
    ids: &[String],
    experience: &BTreeMap<String, f64>,
    levels: &Levels,
    exercising: Option<bool>,
) -> Value {
    let mut by_level: serde_json::Map<String, Value> = (0..=levels.thresholds.len())
        .map(|l| (Levels::name(l), json!(0)))
        .collect();
    let mut values = Vec::new();
    let mut unread = 0;
    for id in ids {
        match experience.get(id) {
            Some(x) => {
                let name = Levels::name(levels.level(*x));
                let n = by_level[&name].as_u64().unwrap_or(0) + 1;
                by_level.insert(name, json!(n));
                values.push(*x);
            }
            None => unread += 1,
        }
    }
    let lowest = values.iter().copied().reduce(f64::min);
    let mean = (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64);
    let at_max = !ids.is_empty()
        && unread == 0
        && values
            .iter()
            .all(|x| levels.level(*x) >= levels.training_max);
    let mut out = json!({
        "levels": by_level,
        "lowest": lowest.map(round3),
        "mean": mean.map(round3),
        "exercising": exercising,
        "training_max_level": Levels::name(levels.training_max),
        "at_training_max": at_max,
        "unread": unread,
    });
    if let Some((next, max)) = exercise_days(&values, levels) {
        out["days_to_next_level"] = json!(next);
        out["days_to_training_max"] = json!(max);
    }
    out
}

/// Days of exercise (the defines' UNIT_EXPERIENCE_PER_TRAINING_DAY) until the first division below the training
/// maximum gains a level, and until the last one stands at the maximum (pure; whole days, rounded up). None
/// without the daily gain or without a division below the maximum.
pub(super) fn exercise_days(values: &[f64], levels: &Levels) -> Option<(u64, u64)> {
    let per_day = levels.per_day?;
    let target = *levels.thresholds.get(levels.training_max.checked_sub(1)?)?;
    let below: Vec<f64> = values.iter().copied().filter(|x| *x < target).collect();
    let days = |gap: f64| (gap / per_day).ceil().max(0.0) as u64;
    let next = below
        .iter()
        .map(|x| {
            let t = levels
                .thresholds
                .iter()
                .copied()
                .find(|t| t > x)
                .unwrap_or(target);
            days(t - x)
        })
        .min()?;
    let max = below.iter().map(|x| days(target - x)).max()?;
    Some((next, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VANILLA: &str = "NMilitary = {\n\tUNIT_EXPERIENCE_SCALE = 1.0,\n\tTRAINING_MAX_LEVEL = 2,\n\tDEPLOY_TRAINING_MAX_LEVEL = 1,\n\tUNIT_EXP_LEVELS = { 0.1, 0.3, 0.75, 0.9 },\t\t-- Experience needed\n}\nNCountry = {\n\tGIE_EXILE_TROOPS_DEPLOY_TRAINING_MAX_LEVEL = 3,\n}\n";

    fn vanilla() -> Levels {
        levels_from(&[VANILLA.to_string()]).unwrap()
    }

    #[test]
    fn the_levels_come_from_the_defines_and_a_later_file_wins() {
        assert_eq!(
            vanilla(),
            Levels {
                thresholds: vec![0.1, 0.3, 0.75, 0.9],
                training_max: 2,
                per_day: None,
            }
        );
        let modded = levels_from(&[
            VANILLA.to_string(),
            "NDefines.NMilitary.TRAINING_MAX_LEVEL = 3\nNDefines.NMilitary.UNIT_EXP_LEVELS = { 0.2, 0.4, 0.6, 0.8, 0.95 }\n".to_string(),
        ])
        .unwrap();
        assert_eq!(modded.training_max, 3);
        assert_eq!(modded.thresholds, vec![0.2, 0.4, 0.6, 0.8, 0.95]);
        assert_eq!(Levels::name(5), "level_5");
        assert_eq!(
            levels_from(&["NMilitary = { TRAINING_MAX_LEVEL = 2 }".to_string()]),
            None
        );
    }

    #[test]
    fn a_level_counts_the_thresholds_at_or_below_the_experience() {
        let l = vanilla();
        assert_eq!(l.level(0.0), 0);
        assert_eq!(l.level(0.0999), 0);
        assert_eq!(l.level(0.1), 1);
        assert_eq!(l.level(0.3), 2);
        assert_eq!(l.level(0.74), 2);
        assert_eq!(l.level(0.9), 4);
        assert_eq!(Levels::name(l.level(0.05)), "green");
        assert_eq!(Levels::name(l.level(0.35)), "regular");
        assert_eq!(
            division_json(0.12345, &l),
            json!({"experience":0.123,"level":"trained"})
        );
    }

    #[test]
    fn an_army_is_at_training_max_only_when_every_division_reads_regular_or_better() {
        let l = vanilla();
        let ids: Vec<String> = ["1", "2", "3"].iter().map(|s| s.to_string()).collect();
        let xp = |v: &[f64]| -> BTreeMap<String, f64> {
            ids.iter().cloned().zip(v.iter().copied()).collect()
        };
        let s = army_summary(&ids, &xp(&[0.05, 0.3, 0.8]), &l, Some(true));
        assert_eq!(
            s,
            json!({"levels":{"green":1,"trained":0,"regular":1,"seasoned":1,"veteran":0},
                "lowest":0.05,"mean":0.383,"exercising":true,"training_max_level":"regular",
                "at_training_max":false,"unread":0})
        );
        let s = army_summary(&ids, &xp(&[0.3, 0.31, 0.95]), &l, Some(false));
        assert_eq!(s["at_training_max"], true);
        // an unread division never counts as at max
        let s = army_summary(&ids, &xp(&[0.3, 0.31]), &l, None);
        assert_eq!(
            (s["at_training_max"].clone(), s["unread"].clone()),
            (json!(false), json!(1))
        );
        assert_eq!(
            army_summary(&[], &BTreeMap::new(), &l, None)["at_training_max"],
            false
        );
    }

    #[test]
    fn the_days_of_exercise_come_from_the_defines_daily_gain() {
        let mut l = vanilla();
        assert_eq!(exercise_days(&[0.05, 0.3], &l), None);
        l.per_day = levels_from(&[format!(
            "{VANILLA}NMilitary = {{ UNIT_EXPERIENCE_PER_TRAINING_DAY = 0.0015, }}"
        )])
        .unwrap()
        .per_day;
        assert_eq!(l.per_day, Some(0.0015));
        // 0.05 -> 0.1 is 34 days (the first level), 0.05 -> 0.3 is 167 (the training maximum)
        assert_eq!(exercise_days(&[0.05, 0.25, 0.3], &l), Some((34, 167)));
        // every division at the maximum: nothing to gain
        assert_eq!(exercise_days(&[0.3, 0.8], &l), None);
        let ids: Vec<String> = ["1", "2"].iter().map(|s| s.to_string()).collect();
        let xp: BTreeMap<String, f64> = ids.iter().cloned().zip([0.25, 0.3]).collect();
        let s = army_summary(&ids, &xp, &l, Some(false));
        assert_eq!(
            (
                s["days_to_next_level"].clone(),
                s["days_to_training_max"].clone()
            ),
            (json!(34), json!(34))
        );
    }

    /// Manual read-only check against a running game (no input, no pause):
    /// `HOI4_SESSION=<dir>/session.json cargo test live_division_experience -- --ignored --nocapture`
    /// (the session from `hoi4-live-native --attach PID DIR`; the test binary signed with the debugger entitlement)
    #[test]
    #[ignore]
    fn live_division_experience_prints_for_manual_comparison() {
        let path = std::env::var("HOI4_SESSION").expect("HOI4_SESSION");
        let process = crate::platform::open(std::path::Path::new(&path)).unwrap();
        let view = super::super::armies::armies(process.as_ref()).unwrap();
        for a in view["armies"].as_array().into_iter().flatten() {
            eprintln!("{} {}", a["army"], a["experience"]);
        }
        eprintln!("{}", view["division_experience"]);
    }
}
